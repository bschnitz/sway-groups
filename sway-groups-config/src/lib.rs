use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
#[derive(Default)]
pub struct SwaygConfig {
    pub defaults: DefaultsConfig,
    pub bar: BarConfig,
    /// Assignment rules: when the daemon sees a new workspace whose name
    /// matches a rule, it assigns the workspace to the specified groups
    /// and/or marks it global — instead of adding it to the active group.
    #[serde(default)]
    pub assign: Vec<AssignRule>,
}

/// Controls how [`AssignRule::match_pattern`] is interpreted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MatchType {
    #[default]
    Exact,
    Regex,
}

/// A rule that controls which groups a newly created workspace is added to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssignRule {
    /// Pattern to match against the workspace name.
    #[serde(rename = "match")]
    pub match_pattern: String,
    /// How to interpret `match_pattern`. Default: `"exact"`.
    #[serde(default)]
    pub match_type: MatchType,
    /// Groups to add the workspace to. If non-empty, replaces the default
    /// "add to active group" behaviour.
    #[serde(default)]
    pub groups: Vec<String>,
    /// Whether to mark the workspace as global.
    #[serde(default)]
    pub global: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DefaultsConfig {
    pub default_group: String,
    pub default_workspace: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BarConfig {
    pub workspaces: BarSectionConfig,
    pub groups: BarSectionConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BarSectionConfig {
    pub socket_instance: String,
    pub display: BarDisplay,
    pub show_global: bool,
    pub show_empty: bool,
    /// How long the bar modifier has to be held before the folds with
    /// `expand_on_modifier` open (workspaces bar only).
    pub expand_delay_ms: u64,
    /// Fold rules for the workspaces bar (ignored for the groups bar).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapse: Vec<CollapseRule>,
}

/// Shows every workspace whose name matches `pattern` as a single widget
/// labelled `label` in the workspaces bar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollapseRule {
    /// Regex matched against the workspace name (unanchored, like `[[assign]]`).
    pub pattern: String,
    /// Text of the folded widget; the number of workspaces is appended.
    pub label: String,
    /// Holding the bar modifier shows the workspaces one by one again.
    #[serde(default = "default_true")]
    pub expand_on_modifier: bool,
    /// When `nav next`/`nav prev` stop on every workspace of the fold.
    #[serde(default)]
    pub step_through: StepThrough,
}

/// When `nav next`/`nav prev` stop on every workspace of a fold rather than
/// once on the fold, on the workspace of it focused last.
///
/// In TOML it is `true`, `false` or `"expanded"`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "StepThroughValue", into = "StepThroughValue")]
pub enum StepThrough {
    /// Always (`true`).
    #[default]
    Always,
    /// Never (`false`).
    Never,
    /// While the bar shows the fold expanded (`"expanded"`).
    Expanded,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StepThroughValue {
    Bool(bool),
    Text(String),
}

impl TryFrom<StepThroughValue> for StepThrough {
    type Error = String;

    fn try_from(value: StepThroughValue) -> Result<Self, Self::Error> {
        match value {
            StepThroughValue::Bool(true) => Ok(Self::Always),
            StepThroughValue::Bool(false) => Ok(Self::Never),
            StepThroughValue::Text(text) if text == "expanded" => Ok(Self::Expanded),
            StepThroughValue::Text(text) => Err(format!(
                "step_through must be true, false or \"expanded\", not \"{}\"",
                text
            )),
        }
    }
}

impl From<StepThrough> for StepThroughValue {
    fn from(value: StepThrough) -> Self {
        match value {
            StepThrough::Always => Self::Bool(true),
            StepThrough::Never => Self::Bool(false),
            StepThrough::Expanded => Self::Text("expanded".to_string()),
        }
    }
}

/// Default of [`BarSectionConfig::expand_delay_ms`].
pub const DEFAULT_EXPAND_DELAY_MS: u64 = 300;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BarDisplay {
    All,
    Active,
    None,
}

impl Default for DefaultsConfig {
    fn default() -> Self {
        Self {
            default_group: "0".to_string(),
            default_workspace: "0".to_string(),
        }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            workspaces: BarSectionConfig {
                socket_instance: "swayg_workspaces".to_string(),
                display: BarDisplay::All,
                show_global: true,
                show_empty: true,
                expand_delay_ms: DEFAULT_EXPAND_DELAY_MS,
                collapse: Vec::new(),
            },
            groups: BarSectionConfig {
                socket_instance: "swayg_groups".to_string(),
                display: BarDisplay::All,
                show_global: true,
                show_empty: true,
                expand_delay_ms: DEFAULT_EXPAND_DELAY_MS,
                collapse: Vec::new(),
            },
        }
    }
}

impl Default for BarSectionConfig {
    fn default() -> Self {
        Self {
            socket_instance: String::new(),
            display: BarDisplay::All,
            show_global: true,
            show_empty: true,
            expand_delay_ms: DEFAULT_EXPAND_DELAY_MS,
            collapse: Vec::new(),
        }
    }
}

impl SwaygConfig {
    /// Return all assignment rules whose pattern matches the given workspace name.
    pub fn matching_rules(&self, ws_name: &str) -> Vec<&AssignRule> {
        self.assign
            .iter()
            .filter(|rule| match rule.match_type {
                MatchType::Exact => rule.match_pattern == ws_name,
                MatchType::Regex => regex::Regex::new(&rule.match_pattern)
                    .map(|re| re.is_match(ws_name))
                    .unwrap_or(false),
            })
            .collect()
    }

    pub fn config_path() -> Option<PathBuf> {
        let dirs = directories::ProjectDirs::from("com", "swayg", "swayg")?;
        Some(dirs.config_dir().join("config.toml"))
    }

    pub fn load() -> anyhow::Result<Self> {
        if let Ok(env_path) = std::env::var("SWAYG_CONFIG") {
            return Self::load_from(std::path::Path::new(&env_path));
        }
        let path = Self::config_path()
            .ok_or_else(|| anyhow::anyhow!("Could not determine config directory"))?;
        Self::load_from(&path)
    }

    pub fn load_from(path: &std::path::Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        let config: SwaygConfig = toml::from_str(&content)?;
        Ok(config)
    }

    pub fn dump(&self) -> anyhow::Result<String> {
        let mut output = String::new();
        output.push_str("# swayg configuration\n");
        output.push_str("# Place at: ~/.config/swayg/config.toml\n\n");
        output.push_str(&toml::to_string_pretty(self)?);
        Ok(output)
    }

    pub fn dump_to(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = self.dump()?;
        std::fs::write(path, content)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_through(value: &str) -> Result<StepThrough, toml::de::Error> {
        let config: SwaygConfig = toml::from_str(&format!(
            "[[bar.workspaces.collapse]]\npattern = \"x\"\nlabel = \"x\"\n{}",
            value
        ))?;
        Ok(config.bar.workspaces.collapse[0].step_through)
    }

    #[test]
    fn step_through_takes_a_bool_or_expanded() {
        assert_eq!(step_through("").unwrap(), StepThrough::Always);
        assert_eq!(
            step_through("step_through = true").unwrap(),
            StepThrough::Always
        );
        assert_eq!(
            step_through("step_through = false").unwrap(),
            StepThrough::Never
        );
        assert_eq!(
            step_through("step_through = \"expanded\"").unwrap(),
            StepThrough::Expanded
        );
        assert!(step_through("step_through = \"sometimes\"").is_err());
    }

    #[test]
    fn step_through_survives_a_dump() {
        let mut config = SwaygConfig::default();
        config.bar.workspaces.collapse.push(CollapseRule {
            pattern: "x".to_string(),
            label: "x".to_string(),
            expand_on_modifier: true,
            step_through: StepThrough::Expanded,
        });
        let dumped = config.dump().unwrap();
        assert_eq!(toml::from_str::<SwaygConfig>(&dumped).unwrap(), config);
    }

    #[test]
    fn the_expand_delay_defaults_to_300_ms() {
        let config: SwaygConfig = toml::from_str("[bar.workspaces]\nshow_empty = false").unwrap();
        assert_eq!(config.bar.workspaces.expand_delay_ms, 300);
    }
}
