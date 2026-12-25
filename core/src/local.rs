use crate::model::AgentKind;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct LocalSpec {
    pub kind: AgentKind,
    pub cwd: PathBuf,
    pub prompt: String,
    pub custom: String,
}

impl LocalSpec {
    pub fn title(&self) -> String {
        match self.kind {
            AgentKind::Custom => self.custom.split_whitespace().next().unwrap_or("Command").to_string(),
            k => k.label().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        let mut spec = LocalSpec { kind: AgentKind::ClaudeCode, cwd: PathBuf::from("."), prompt: String::new(), custom: String::new() };
        assert_eq!(spec.title(), "Claude Code");
        spec.kind = AgentKind::Custom;
        spec.custom = "aider --model sonnet".into();
        assert_eq!(spec.title(), "aider");
    }
}
