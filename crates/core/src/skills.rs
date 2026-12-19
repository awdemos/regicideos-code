use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use regicideos_runtime::{HostError, SkillLookup};
use thiserror::Error;

/// Hierarchical Markdown skills with on-demand detail loading.
#[derive(Clone, Debug)]
pub struct SkillStore {
    root: PathBuf,
    entries: BTreeMap<String, SkillEntry>,
}

#[derive(Clone, Debug)]
struct SkillEntry {
    description: String,
    children: BTreeMap<String, SkillEntry>,
    document: Option<String>,
}

/// Skill directory and frontmatter failures.
#[derive(Debug, Error)]
pub enum SkillError {
    /// The directory could not be read.
    #[error("cannot read skills: {0}")]
    Io(#[from] std::io::Error),
    /// Frontmatter is missing or invalid.
    #[error("invalid skill frontmatter in {path}: {message}")]
    Frontmatter {
        /// File containing the invalid metadata.
        path: PathBuf,
        /// Validation detail.
        message: String,
    },
    /// A requested skill path does not exist.
    #[error("unknown skill: {0}")]
    NotFound(String),
}

impl SkillStore {
    /// Loads only metadata and file contents for later on-demand use.
    ///
    /// # Errors
    ///
    /// Returns an error for unreadable files or invalid frontmatter.
    pub fn load(root: impl AsRef<Path>) -> Result<Self, SkillError> {
        let root = root.as_ref().to_path_buf();
        let mut entries = BTreeMap::new();
        load_group(&root, &mut entries)?;
        Ok(Self { root, entries })
    }

    /// Returns the compact top-level index used at conversation start.
    #[must_use]
    pub fn starting_context(&self) -> String {
        self.entries
            .iter()
            .map(|(name, entry)| format!("{name}: {}", entry.description))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Loads one nested skill document or the compact index of a group.
    ///
    /// # Errors
    ///
    /// Returns [`SkillError::NotFound`] when the requested path does not exist.
    pub fn describe(&self, name: &str) -> Result<String, SkillError> {
        let mut components = name.split('/').filter(|component| !component.is_empty());
        let Some(first) = components.next() else {
            return Err(SkillError::NotFound(name.to_owned()));
        };
        let mut entry = self
            .entries
            .get(first)
            .ok_or_else(|| SkillError::NotFound(name.to_owned()))?;
        for component in components {
            entry = entry
                .children
                .get(component)
                .ok_or_else(|| SkillError::NotFound(name.to_owned()))?;
        }
        if let Some(document) = &entry.document {
            return Ok(document.clone());
        }
        Ok(entry
            .children
            .iter()
            .map(|(child, entry)| format!("{child}: {}", entry.description))
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// Returns the root used to load this store.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl SkillLookup for SkillStore {
    fn describe(&self, name: &str) -> Result<String, HostError> {
        self.describe(name).map_err(|error| HostError::Unsupported {
            name: error.to_string(),
        })
    }
}

fn load_group(root: &Path, entries: &mut BTreeMap<String, SkillEntry>) -> Result<(), SkillError> {
    for item in fs::read_dir(root)? {
        let item = item?;
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            let mut children = BTreeMap::new();
            load_group(&path, &mut children)?;
            let description = if path.join("SKILL.md").is_file() {
                metadata(&path.join("SKILL.md"))?.1
            } else {
                format!("Skill group {name}")
            };
            let document = if children.is_empty() && path.join("SKILL.md").is_file() {
                Some(fs::read_to_string(path.join("SKILL.md"))?)
            } else {
                None
            };
            entries.insert(
                name,
                SkillEntry {
                    description,
                    children,
                    document,
                },
            );
        } else if path.extension().is_some_and(|extension| extension == "md") {
            let (skill_name, description) = metadata(&path)?;
            let document = fs::read_to_string(&path)?;
            entries.insert(
                skill_name,
                SkillEntry {
                    description,
                    children: BTreeMap::new(),
                    document: Some(document),
                },
            );
        }
    }
    Ok(())
}

fn metadata(path: &Path) -> Result<(String, String), SkillError> {
    let text = fs::read_to_string(path)?;
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Err(SkillError::Frontmatter {
            path: path.to_path_buf(),
            message: "expected opening ---".to_owned(),
        });
    }
    let mut name = None;
    let mut description = None;
    for line in lines.by_ref() {
        if line.trim() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("description:") {
            description = Some(value.trim().to_owned());
        }
    }
    let name = name
        .filter(|name| !name.is_empty())
        .ok_or_else(|| SkillError::Frontmatter {
            path: path.to_path_buf(),
            message: "name is required".to_owned(),
        })?;
    let description = description
        .filter(|description| !description.is_empty())
        .ok_or_else(|| SkillError::Frontmatter {
            path: path.to_path_buf(),
            message: "description is required".to_owned(),
        })?;
    Ok((name, description))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_hundred_skills_keep_starting_context_small_and_nested_loading_works() {
        let temp = tempfile::tempdir().expect("temp skills");
        for index in 0..200 {
            let group = temp.path().join(format!("group-{}", index % 20));
            std::fs::create_dir_all(&group).expect("group directory");
            std::fs::write(
                group.join(format!("skill-{index}.md")),
                format!("---\nname: skill-{index}\ndescription: Test skill {index}\n---\n\n# Skill {index}\nDetailed instructions.\n"),
            ).expect("skill fixture");
        }
        let store = SkillStore::load(temp.path()).expect("skills load");
        assert!(store.starting_context().len() / 4 < 4000);
        let nested = store
            .describe("group-3/skill-103")
            .expect("nested skill loads");
        assert!(nested.contains("Detailed instructions."));
        let children = store.describe("group-3").expect("group loads");
        assert!(children.contains("skill-103"));
    }
}
