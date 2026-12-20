use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MOST: usize = 1000;

#[derive(Clone, Debug)]
pub struct Block {
    pub line: usize,
    pub output: usize,
    pub end: Option<usize>,
    pub code: Option<i32>,
    pub command: String,
    started: Instant,
    took: Option<Duration>,
}

impl Block {
    pub fn failed(&self) -> bool {
        self.code.is_some_and(|c| c != 0)
    }

    pub fn summary(&self) -> String {
        let time = match self.took {
            Some(t) if t < Duration::from_secs(10) => format!("{:.1} s", t.as_secs_f32()),
            Some(t) => crate::done::lasted(t),
            None => format!("running for {}", crate::done::lasted(self.started.elapsed())),
        };
        match self.code {
            Some(c) if c != 0 => format!("exit {c}  ·  {time}"),
            _ => time,
        }
    }
}

#[derive(Default)]
pub struct Marks {
    pub all: VecDeque<Block>,
}

impl Marks {
    pub fn starts(&mut self, line: usize, output: usize, command: String) {
        self.stop();
        self.all.retain(|b| b.line < line);
        self.all.push_back(Block { line, output, end: None, code: None, command, started: Instant::now(), took: None });
        if self.all.len() > MOST {
            self.all.pop_front();
        }
    }

    pub fn ends(&mut self, row: usize, code: Option<i32>) {
        let Some(b) = self.all.back_mut().filter(|b| b.end.is_none()) else { return };
        if row < b.output {
            self.all.pop_back();
            return;
        }
        (b.end, b.code, b.took) = (Some(row), code, Some(b.started.elapsed()));
    }

    pub fn stop(&mut self) {
        if self.all.back().is_some_and(|b| b.end.is_none()) {
            self.all.pop_back();
        }
    }

    pub fn at(&self, row: usize) -> Option<&Block> {
        self.all.iter().rev().find(|b| b.line <= row).filter(|b| b.end.is_none_or(|e| row < e.max(b.line + 1)))
    }

    pub fn before(&self, row: usize) -> Option<usize> {
        self.all.iter().rev().map(|b| b.line).find(|l| *l < row)
    }

    pub fn after(&self, row: usize) -> Option<usize> {
        self.all.iter().map(|b| b.line).find(|l| *l > row)
    }
}

const BASH: &str = r#"[ -e ~/.hushlogin ] || cat /run/motd.dynamic /etc/motd 2>/dev/null
[ -r /etc/profile ] && . /etc/profile
if [ -r ~/.bash_profile ]; then . ~/.bash_profile
elif [ -r ~/.bash_login ]; then . ~/.bash_login
elif [ -r ~/.profile ]; then . ~/.profile
fi
exec 9<&-
__burrow_done() { local code=$?; printf '\033]133;D;%s\007' "$code"; return "$code"; }
PROMPT_COMMAND="__burrow_done${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
PS0='\e]133;C\a'"$PS0""#;

const ZSH: &str = r#"if [ -n "$BURROW_ZDOTDIR" ]; then export ZDOTDIR="$BURROW_ZDOTDIR"; else unset ZDOTDIR; fi
rm -f -- "$BURROW_ZSH/.zshenv"; rmdir -- "$BURROW_ZSH"; unset BURROW_ZSH BURROW_ZDOTDIR
[ -r "${ZDOTDIR:-$HOME}/.zshenv" ] && . "${ZDOTDIR:-$HOME}/.zshenv"
__burrow_start() { printf '\033]133;C\007'; }
__burrow_done() { printf '\033]133;D;%s\007' "$?"; }
typeset -ga precmd_functions preexec_functions
precmd_functions=(__burrow_done $precmd_functions)
preexec_functions+=(__burrow_start)"#;

const FISH: &str = r#"function __burrow_start --on-event fish_preexec; printf '\e]133;C\a'; end; function __burrow_done --on-event fish_postexec; printf '\e]133;D;%s\a' $status; end"#;

pub const ASK_SHELL: &str = "printf '%s\\n' \"$SHELL\"";

pub fn start_script(shell: &str) -> Option<String> {
    let shell = shell.lines().map(str::trim).rfind(|l| l.starts_with('/'))?;
    let quoted = crate::ssh::shell_quote(shell);
    match shell.rsplit('/').next()? {
        "bash" => Some(format!("SHELL={quoted} exec {quoted} --rcfile /dev/fd/9 -i 9<<'BURROW_END'\n{BASH}\nBURROW_END\n")),
        "zsh" => Some(format!(
            "d=$(mktemp -d) || exec {quoted} -l\ncat > \"$d/.zshenv\" <<'BURROW_END'\n{ZSH}\nBURROW_END\nBURROW_ZSH=\"$d\" BURROW_ZDOTDIR=\"$ZDOTDIR\" ZDOTDIR=\"$d\" exec {quoted} -l -i\n"
        )),
        "fish" => Some(format!("exec {quoted} -l -C {}", crate::ssh::shell_quote(FISH))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_shells_get_marks() {
        assert!(start_script("/bin/bash\n").unwrap().contains("--rcfile /dev/fd/9"));
        assert!(start_script("Welcome\n/usr/bin/zsh\n").unwrap().contains("ZDOTDIR"));
        assert!(start_script("/usr/bin/fish").unwrap().starts_with("exec '/usr/bin/fish'") || start_script("/usr/bin/fish").unwrap().starts_with("exec /usr/bin/fish"));
        for other in ["/bin/sh", "/bin/ash", "", "% Invalid input detected", "/usr/sbin/nologin"] {
            assert!(start_script(other).is_none(), "{other}");
        }
    }

    #[test]
    fn marks_become_blocks() {
        let mut p = crate::term::parser(10, 40, 100);
        p.process(b"\x1b]133;D;0\x07me@web:~$ make all\r\n\x1b]133;C\x07one\r\ntwo\r\n\x1b]133;D;2\x07me@web:~$ ");
        let b = p.callbacks().marks.all[0].clone();
        assert_eq!((b.line, b.output, b.end, b.code, b.command.as_str()), (0, 1, Some(3), Some(2), "make all"));
        assert!(b.failed() && b.summary().starts_with("exit 2"));
        assert_eq!(crate::term::output_of(&mut p, &b), "one\ntwo");
        let m = &p.callbacks().marks;
        assert_eq!((m.at(2).map(|b| b.line), m.at(3).map(|b| b.line), m.before(3), m.after(0)), (Some(0), None, Some(0), None));
        p.process(b"seq 20\r\n\x1b]133;C\x07");
        for i in 0..20 {
            p.process(format!("{i}\r\n").as_bytes());
        }
        p.process(b"\x1b]133;D;0\x07me@web:~$ ");
        let b = p.callbacks().marks.all[1].clone();
        assert_eq!((b.line, b.output, b.end), (3, 4, Some(24)));
        assert_eq!(crate::term::output_of(&mut p, &b).lines().count(), 20);
        p.process(b"clear\r\n\x1b]133;C\x07\x1b[H\x1b[2J\x1b]133;D;0\x07me@web:~$ ");
        assert_eq!(p.callbacks().marks.all.len(), 2, "a cleared screen leaves no block of its own");
    }
}
