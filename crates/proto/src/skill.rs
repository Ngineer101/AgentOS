//! Skills: folders of instructions (a `SKILL.md`, and maybe scripts and
//! reference files) that agents load when a task calls for them.
//!
//! The host owns the list. Skills you installed for yourself
//! (`~/.agents/skills`, where `npx skills add` puts them, `~/.claude/skills`
//! and `~/.codex/skills`) reach a session only after you approve them, and
//! then as the copy the host took at that moment. A project's own skills
//! (`.agents/skills`, `.claude/skills` in its folder) come with the project.

use serde::{Deserialize, Serialize};

/// Which skills sessions in a workspace get.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceSkills {
    /// Ids of approved skills turned on here (those on everywhere need no entry).
    #[serde(default)]
    pub enabled: Vec<String>,
    /// The skills in the project's own folder.
    #[serde(default = "yes")]
    pub project: bool,
}

fn yes() -> bool {
    true
}

impl Default for WorkspaceSkills {
    fn default() -> Self {
        Self { enabled: vec![], project: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    /// Installed on this computer, never approved: no session sees it.
    New,
    /// Approved, and the installed folder is what was approved.
    Approved,
    /// Approved, and the installed folder has changed since. Sessions keep
    /// the approved copy (Codex, which reads the folder itself, gets none)
    /// until the change is approved.
    Changed,
    /// Approved, and no longer installed: sessions keep the approved copy.
    Missing,
}

/// A skill installed for you on the host's computer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Skill {
    /// Where it is installed and its folder's name: `agents:seo-audit`.
    pub skill_id: String,
    /// From its `SKILL.md`, else the folder's name.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The installed folder.
    pub path: String,
    /// The repository it was installed from, when `npx skills` recorded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub state: SkillState,
    /// On in every workspace, not only those that list it.
    #[serde(default)]
    pub everywhere: bool,
    #[serde(default)]
    pub files: u32,
    #[serde(default)]
    pub bytes: u64,
    /// What to know before approving: scripts, tools it pre-approves,
    /// software it tells the agent to install.
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<i64>,
    /// Why it can't be approved as it is (too large, unreadable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// A skill in a workspace's own folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectSkill {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Its folder, from the workspace's: `.agents/skills/release`.
    pub path: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SkillListParams {
    /// Also list this workspace's own skills.
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SkillList {
    pub skills: Vec<Skill>,
    #[serde(default)]
    pub project: Vec<ProjectSkill>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillFile {
    pub path: String,
    pub bytes: u64,
    /// A script, or marked executable.
    #[serde(default)]
    pub script: bool,
}

/// What approving a skill would hand to agents, as it is installed now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillContents {
    pub skill_id: String,
    /// Of every file: `skill.approve` takes it back, so what is approved is
    /// what was shown.
    pub hash: String,
    /// The `SKILL.md`.
    pub text: String,
    pub files: Vec<SkillFile>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillReadParams {
    pub skill_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillApproveParams {
    pub skill_id: String,
    /// The `SkillContents::hash` that was reviewed. Refused if the folder
    /// has changed since.
    pub hash: String,
    /// Kept as it was (off for a new skill) when omitted.
    #[serde(default)]
    pub everywhere: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillUpdateParams {
    pub skill_id: String,
    pub everywhere: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_from_before_skills_uses_its_projects_own() {
        let w: WorkspaceSkills = serde_json::from_str("{}").unwrap();
        assert_eq!(w, WorkspaceSkills::default());
        assert!(w.project && w.enabled.is_empty());
    }
}
