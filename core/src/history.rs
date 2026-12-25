use crate::model::data_dir;
use crate::clock::{self};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const DAY: i64 = 86_400;

pub const KEEP: i64 = 30 * DAY;

const APART: i64 = 240;

const TRIM_AT: u64 = 1_200_000;

const FULL: f64 = 0.95;

pub const STATS_CMD: &str = "cut -d' ' -f1 /proc/loadavg; nproc; free -b | awk '/^Mem:/{print $2\" \"$3}'; df -B1 / | awk 'NR==2{print $2\" \"$3}'; cut -d. -f1 /proc/uptime";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub at: i64,
    pub load: f32,
    pub cpus: u32,
    pub mem: (u64, u64),
    pub disk: (u64, u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Cpu,
    Memory,
    Disk,
}

impl Sample {
    pub fn share(&self, what: What) -> f32 {
        let part = |(all, used): (u64, u64)| used as f32 / all.max(1) as f32 * 100.0;
        match what {
            What::Cpu => self.load / self.cpus.max(1) as f32 * 100.0,
            What::Memory => part(self.mem),
            What::Disk => part(self.disk),
        }
    }

    fn line(&self) -> String {
        format!("{},{},{},{},{},{},{}\n", self.at, self.load, self.cpus, self.mem.0, self.mem.1, self.disk.0, self.disk.1)
    }

    fn read(line: &str) -> Option<Sample> {
        let p: Vec<&str> = line.trim().split(',').collect();
        let [at, load, cpus, m0, m1, d0, d1] = p.as_slice() else { return None };
        Some(Sample { at: at.parse().ok()?, load: load.parse().ok()?, cpus: cpus.parse().ok()?, mem: (m0.parse().ok()?, m1.parse().ok()?), disk: (d0.parse().ok()?, d1.parse().ok()?) })
    }
}

pub fn parse(out: &str) -> Option<(Sample, u64)> {
    let l: Vec<&str> = out.lines().map(str::trim).collect();
    let pair = |s: &str| -> Option<(u64, u64)> {
        let mut it = s.split_whitespace();
        Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
    };
    let s = Sample { at: clock::unix(), load: l.first()?.parse().ok()?, cpus: l.get(1)?.parse().ok()?, mem: pair(l.get(2)?)?, disk: pair(l.get(3)?)? };
    Some((s, l.get(4)?.parse().ok()?))
}

fn path(dir: &Path, host_id: &str) -> Option<PathBuf> {
    (!host_id.is_empty() && host_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| dir.join(format!("{host_id}.csv")))
}

pub fn folder() -> PathBuf {
    let d = data_dir().join("load");
    if std::fs::create_dir_all(&d).is_ok() {
        crate::secure::restrict_dir(&d);
    }
    d
}

pub fn load_from(dir: &Path, host_id: &str, since: i64) -> Vec<Sample> {
    let text = path(dir, host_id).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut v: Vec<Sample> = text.lines().filter_map(Sample::read).filter(|s| s.at >= since).collect();
    v.sort_by_key(|s| s.at);
    v
}

pub fn save_to(dir: &Path, host_id: &str, s: &Sample) -> std::io::Result<()> {
    let Some(p) = path(dir, host_id) else { return Ok(()) };
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > TRIM_AT) {
        let kept: String = load_from(dir, host_id, s.at - KEEP).iter().map(Sample::line).collect();
        let fresh = p.with_extension("new");
        std::fs::write(&fresh, kept)?;
        std::fs::rename(fresh, &p)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(p)?.write_all(s.line().as_bytes())
}

type Known = HashMap<String, (i64, Option<f64>)>;

static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();

pub fn record(host_id: &str, s: &Sample) {
    let recent = KNOWN.get_or_init(Default::default).lock().get(host_id).is_some_and(|(at, _)| (0..APART).contains(&(s.at - at)));
    if recent {
        return;
    }
    let dir = folder();
    let mut all = load_from(&dir, host_id, s.at - KEEP);
    if !all.last().is_some_and(|l| (0..APART).contains(&(s.at - l.at))) {
        let _ = save_to(&dir, host_id, s);
        all.push(*s);
    }
    let latest = all.last().map_or(s.at, |l| l.at);
    let forecast = days_left(&all);
    KNOWN.get_or_init(Default::default).lock().insert(host_id.to_string(), (latest, forecast));
}

pub fn full_in(host_id: &str) -> Option<f64> {
    KNOWN.get_or_init(Default::default).lock().get(host_id)?.1
}

fn middle(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

pub fn days_left(all: &[Sample]) -> Option<f64> {
    let last = all.last()?;
    let mut days: Vec<(i64, Vec<f64>)> = vec![];
    for s in all.iter().filter(|s| s.at > last.at - 14 * DAY && s.disk.0 == last.disk.0) {
        let day = s.at.div_euclid(DAY);
        match days.last_mut() {
            Some((d, v)) if *d == day => v.push(s.disk.1 as f64),
            _ => days.push((day, vec![s.disk.1 as f64])),
        }
    }
    let points: Vec<(f64, f64)> = days.into_iter().map(|(d, mut v)| (d as f64, middle(&mut v))).collect();
    if points.len() < 4 {
        return None;
    }
    let mut slopes: Vec<f64> = points.iter().enumerate().flat_map(|(i, a)| points[i + 1..].iter().map(move |b| (b.1 - a.1) / (b.0 - a.0))).collect();
    let a_day = middle(&mut slopes);
    let room = last.disk.0 as f64 * FULL - last.disk.1 as f64;
    if a_day <= 0.0 || last.disk.0 == 0 {
        return None;
    }
    Some((room / a_day).max(0.0)).filter(|d| *d < 365.0)
}

pub fn runs(points: &[(i64, f32)]) -> Vec<&[(i64, f32)]> {
    let mut gaps: Vec<i64> = points.windows(2).map(|w| w[1].0 - w[0].0).collect();
    gaps.sort_unstable();
    let usual = gaps.get(gaps.len() / 2).copied().unwrap_or(300);
    points.chunk_by(|a, b| b.0 - a.0 <= (usual * 3).clamp(1200, 5 * 3600)).collect()
}

pub fn thin(points: &[(i64, f32)], step: i64) -> Vec<(i64, f32)> {
    points
        .chunk_by(|a, b| a.0.div_euclid(step) == b.0.div_euclid(step))
        .filter_map(|c| c.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)))
        .collect()
}

pub fn forecast_text(days: f64) -> String {
    match days.round() as i64 {
        0 => "The disk is almost full.".into(),
        1 => "At this pace the disk is full in about a day.".into(),
        n => format!("At this pace the disk is full in about {n} days."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hours: i64, used: u64) -> Sample {
        Sample { at: hours * 3600, load: 0.5, cpus: 2, mem: (100, 40), disk: (1000, used) }
    }

    #[test]
    fn foresees_a_full_disk() {
        let growing: Vec<Sample> = (0..10 * 24).map(|h| at(h, 500 + (h / 24 * 10) as u64)).collect();
        assert_eq!(days_left(&growing).map(f64::round), Some(36.0));
        let steady: Vec<Sample> = (0..10 * 24).map(|h| at(h, 500)).collect();
        assert_eq!(days_left(&steady), None);
        assert_eq!(days_left(&growing[..48]), None);
        let mut one_jump = steady.clone();
        one_jump.iter_mut().skip(9 * 24).for_each(|s| s.disk.1 = 900);
        assert_eq!(days_left(&one_jump), None);
        let mut resized = growing.clone();
        resized.iter_mut().take(8 * 24).for_each(|s| s.disk.0 = 400);
        assert_eq!(days_left(&resized), None);
        assert_eq!(days_left(&[]), None);
    }

    #[test]
    fn breaks_in_the_data_stay_visible() {
        let points: Vec<(i64, f32)> = [0, 300, 600, 900, 90_000, 90_300].map(|t| (t, 1.0)).to_vec();
        assert_eq!(runs(&points).iter().map(|r| r.len()).collect::<Vec<_>>(), [4, 2]);
        assert_eq!(thin(&[(0, 1.0), (5, 9.0), (12, 2.0)], 10), [(5, 9.0), (12, 2.0)]);
    }
}
