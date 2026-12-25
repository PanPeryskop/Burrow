use std::time::Duration;

pub fn at_prompt(line: &str) -> bool {
    let t = line.trim_end();
    let mut last = t.chars().rev();
    if last.next() == last.next() {
        return false;
    }
    t.ends_with(['$', '#', '%', '>', '❯', '➜', 'λ']) && crate::danger::strip_prompt(&format!("{t} x")) == "x"
}

pub fn lasted(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_the_shell_waits_again() {
        for yes in ["deploy@web:~/app$ ", "root@db:/#", "[root@db ~]# ", "❯ ", "~ ❯", "$ ", "web-01% ", "sh-5.1$ "] {
            assert!(at_prompt(yes), "{yes}");
        }
        for no in ["deploy@web:~$ make build", "Compiling 45%", "Progress: [####", "Is this ok [y/N]: ", "", "Password:", "total 100%", "45%"] {
            assert!(!at_prompt(no), "{no}");
        }
        assert_eq!(lasted(Duration::from_secs(45)), "45 s");
        assert_eq!(lasted(Duration::from_secs(192)), "3 min 12 s");
        assert_eq!(lasted(Duration::from_secs(3720)), "1 h 2 min");
    }
}
