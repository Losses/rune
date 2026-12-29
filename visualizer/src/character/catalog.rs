//! The character's own animation list, read from its declarative file (see `characters/`).
//!
//! The names belong to the character that brings them. The runtime looks a `Play` name up in the
//! current character's catalog only; there is no list shared between characters.

use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

/// The newest format this runtime reads.
pub const FORMAT: u32 = 1;

/// What an animation drives: a pose of the body, or an expression over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationKind {
    Pose,
    Expression,
}

/// One animation of a character's catalog.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationSpec {
    /// The name a `Play` request uses.
    pub name: String,
    pub kind: AnimationKind,
    /// The pose machine's number (a `pose` animation).
    #[serde(default)]
    pub pose: Option<i32>,
    /// The overlay the pose machine knows (an `expression` animation).
    #[serde(default)]
    pub expression: Option<String>,
    /// How many ticks of the character clock the animation lasts.
    pub ticks: i32,
}

/// A character and the animations it brings.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub format: u32,
    /// The character's name.
    pub name: String,
    #[serde(rename = "animation")]
    animations: Vec<AnimationSpec>,
}

impl Catalog {
    /// Read a catalog from its TOML and check that it is well formed.
    pub fn from_toml(source: &str) -> Result<Self> {
        let catalog: Self = toml::from_str(source).context("the character catalog")?;
        catalog.validate()?;
        Ok(catalog)
    }

    /// Bellamy's catalog, compiled into the program.
    pub fn bellamy() -> Result<Self> {
        Self::from_toml(include_str!("../../characters/bellamy.toml"))
    }

    /// The catalog of Hawkin, the hand, compiled into the program.
    pub fn hawkin() -> Result<Self> {
        Self::from_toml(include_str!("../../characters/hawkin.toml"))
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.format == FORMAT,
            "unsupported catalog format {}",
            self.format
        );
        ensure!(!self.name.trim().is_empty(), "the character needs a name");
        ensure!(
            !self.animations.is_empty(),
            "the character needs animations"
        );
        let mut names = HashSet::new();
        for spec in &self.animations {
            ensure!(!spec.name.trim().is_empty(), "an animation needs a name");
            ensure!(
                names.insert(spec.name.as_str()),
                "duplicate animation {}",
                spec.name
            );
            ensure!(spec.ticks >= 1, "{} needs at least one tick", spec.name);
            match spec.kind {
                AnimationKind::Pose => {
                    ensure!(spec.pose.is_some(), "{} needs a pose number", spec.name);
                }
                AnimationKind::Expression => {
                    ensure!(
                        spec.expression.is_some(),
                        "{} needs an expression",
                        spec.name
                    );
                }
            }
        }
        Ok(())
    }

    /// The animations, in the order the file lists them.
    pub fn animations(&self) -> &[AnimationSpec] {
        &self.animations
    }

    /// The animation under `name`, if this character has one.
    pub fn get(&self, name: &str) -> Option<&AnimationSpec> {
        self.animations.iter().find(|spec| spec.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bellamy_brings_his_own_names() {
        let catalog = Catalog::bellamy().unwrap();
        assert_eq!(catalog.name, "Bellamy");
        for name in [
            "Idle",
            "Bounce",
            "Nod",
            "SideStepRight",
            "SideStepLeft",
            "Walk",
            "Sleep",
            "HeadCircle",
            "Wink",
            "EarTwist",
            "SwayLeft",
            "SwayRight",
            "BigHop",
            "Point",
            "Blink",
            "TongueOut",
            "Grin",
            "HatFlip",
            "LegKickPairs",
            "LegKickCycle",
            "Spin",
        ] {
            assert!(catalog.get(name).is_some(), "{name}");
        }
        assert!(catalog.get("Greet").is_none());
    }

    #[test]
    fn a_catalog_needs_unique_names_and_whole_entries() {
        let base = "format = 1\nname = \"C\"\n";
        let one = "[[animation]]\nname = \"A\"\nkind = \"pose\"\npose = 0\nticks = 1\n";
        assert!(Catalog::from_toml(&format!("{base}{one}")).is_ok());
        assert!(Catalog::from_toml(&format!("{base}{one}{one}")).is_err());
        assert!(Catalog::from_toml(base).is_err());
        let no_pose = "[[animation]]\nname = \"A\"\nkind = \"pose\"\nticks = 1\n";
        assert!(Catalog::from_toml(&format!("{base}{no_pose}")).is_err());
        let no_ticks = "[[animation]]\nname = \"A\"\nkind = \"pose\"\npose = 0\n";
        assert!(Catalog::from_toml(&format!("{base}{no_ticks}")).is_err());
        let zero_ticks = "[[animation]]\nname = \"A\"\nkind = \"pose\"\npose = 0\nticks = 0\n";
        assert!(Catalog::from_toml(&format!("{base}{zero_ticks}")).is_err());
        let bad_kind = "[[animation]]\nname = \"A\"\nkind = \"dance\"\npose = 0\nticks = 1\n";
        assert!(Catalog::from_toml(&format!("{base}{bad_kind}")).is_err());
    }
}
