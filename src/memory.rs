use crate::paths;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub fn default_path() -> Option<PathBuf> {
    paths::home_file(".config/light/memory.md")
}

#[derive(Default)]
pub struct Memory {
    path: Option<PathBuf>,
    facts: Vec<String>,
    suggestions: Vec<String>,
}

impl Memory {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn reload(&mut self) -> io::Result<()> {
        self.facts = match &self.path {
            Some(path) => load(path)?,
            None => Vec::new(),
        };
        Ok(())
    }

    pub fn facts(&self) -> &[String] {
        &self.facts
    }

    pub fn suggestions(&self) -> &[String] {
        &self.suggestions
    }

    pub fn set_suggestions(&mut self, suggestions: Vec<String>) {
        self.suggestions = suggestions;
    }

    pub fn remember(&mut self, fact: &str) -> io::Result<()> {
        add(self.saved_path()?, fact)?;
        self.reload()
    }

    pub fn forget(&mut self, number: usize) -> io::Result<String> {
        let removed = remove(self.saved_path()?, number)?;
        self.reload()?;
        Ok(removed)
    }

    pub fn accept(&mut self, facts: &[String]) -> io::Result<()> {
        for fact in facts {
            self.remember(fact)?;
        }
        self.suggestions.clear();
        Ok(())
    }

    pub fn section(&self) -> Option<String> {
        if self.facts.is_empty() {
            return None;
        }
        let mut text = "\n\n# Memory\nFacts the user asked you to remember about them and their work. Use them when they help; do not recite them unless they are relevant.\n".to_string();
        for fact in &self.facts {
            text.push_str(&format!("- {fact}\n"));
        }
        Some(text)
    }

    fn saved_path(&self) -> io::Result<&Path> {
        self.path()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "no se guarda la memoria"))
    }
}

pub fn load(path: &Path) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text
            .lines()
            .map(|line| line.trim().trim_start_matches("- ").trim())
            .filter(|fact| !fact.is_empty())
            .map(str::to_string)
            .collect()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

pub fn add(path: &Path, fact: &str) -> io::Result<()> {
    let fact = fact.trim();
    if fact.is_empty() || fact.contains('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "el recuerdo está vacío o ocupa varias líneas",
        ));
    }
    let mut facts = load(path)?;
    facts.push(fact.to_string());
    write(path, &facts)
}

pub fn remove(path: &Path, number: usize) -> io::Result<String> {
    let mut facts = load(path)?;
    if number == 0 || number > facts.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no hay ningún recuerdo con ese número",
        ));
    }
    let removed = facts.remove(number - 1);
    write(path, &facts)?;
    Ok(removed)
}

fn write(path: &Path, facts: &[String]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let mut text = String::new();
    for fact in facts {
        text.push_str("- ");
        text.push_str(fact);
        text.push('\n');
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::temp_dir;

    fn temp_file(name: &str) -> PathBuf {
        temp_dir(name).join("memory.md")
    }

    #[test]
    fn the_prompt_section_appears_only_with_facts() {
        let mut memory = Memory::new(None);
        assert!(memory.section().is_none());
        memory.facts = vec!["Me llamo Pepe".to_string()];
        let section = memory.section().unwrap();
        assert!(section.starts_with("\n\n# Memory\n"));
        assert!(section.ends_with("- Me llamo Pepe\n"));
    }

    #[test]
    fn a_missing_file_has_no_facts() {
        let path = temp_file("missing");
        assert!(load(&path).unwrap().is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn facts_are_added_listed_and_removed_by_number() {
        let path = temp_file("crud");
        add(&path, "  Me llamo Pepe  ").unwrap();
        add(&path, "Trabajo en light").unwrap();
        add(&path, "Prefiero respuestas cortas").unwrap();
        assert_eq!(
            load(&path).unwrap(),
            [
                "Me llamo Pepe",
                "Trabajo en light",
                "Prefiero respuestas cortas"
            ]
        );
        assert_eq!(remove(&path, 2).unwrap(), "Trabajo en light");
        assert_eq!(
            load(&path).unwrap(),
            ["Me llamo Pepe", "Prefiero respuestas cortas"]
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "- Me llamo Pepe\n- Prefiero respuestas cortas\n"
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn invalid_facts_and_numbers_are_rejected() {
        let path = temp_file("invalid");
        assert!(add(&path, "   ").is_err());
        assert!(add(&path, "una\notra").is_err());
        add(&path, "uno").unwrap();
        assert!(remove(&path, 0).is_err());
        assert!(remove(&path, 2).is_err());
        assert_eq!(load(&path).unwrap(), ["uno"]);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
