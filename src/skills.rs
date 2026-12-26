use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

const INDEX_DESCRIPTION_CHARS: usize = 160;

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub model_invocable: bool,
}

pub enum Expanded {
    List(String),
    Enable(bool),
    Turn(String),
    Error(String),
}

pub fn default_dirs() -> Vec<PathBuf> {
    match env::var("LIGHT_SKILLS_DIRS") {
        Ok(value) => value
            .split(':')
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .collect(),
        Err(_) => env::var_os("HOME")
            .map(|home| vec![PathBuf::from(home).join(".agents/skills")])
            .unwrap_or_default(),
    }
}

pub fn discover(dirs: &[PathBuf]) -> Vec<Skill> {
    let mut skills: Vec<Skill> = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path().join("SKILL.md"))
            .collect();
        paths.sort();
        for path in paths {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Some(front) = parse_frontmatter(&text) else {
                continue;
            };
            if skills.iter().any(|skill| skill.name == front.name) {
                continue;
            }
            skills.push(Skill {
                name: front.name,
                description: front.description,
                path,
                model_invocable: front.model_invocable,
            });
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

impl Skill {
    pub fn body(&self) -> io::Result<String> {
        let text = fs::read_to_string(&self.path)?;
        Ok(split_frontmatter(&text)
            .map(|(_, body)| body.to_string())
            .unwrap_or(text))
    }
}

pub fn index(skills: &[Skill]) -> String {
    let listed: Vec<&Skill> = skills.iter().filter(|s| s.model_invocable).collect();
    if listed.is_empty() {
        return String::new();
    }
    let mut section = String::from(
        "\n\n# Skills\nThe following skills contain specialized instructions. When a task matches one, \
read its SKILL.md with bash (`cat <path>`, or `sed -n 'START,ENDp' <path>` for long files) and follow it. \
Files a skill refers to are relative to the skill's directory.\n",
    );
    for skill in listed {
        section.push_str(&format!(
            "- {}: {} ({})\n",
            skill.name,
            truncate(&skill.description, INDEX_DESCRIPTION_CHARS),
            skill.path.display()
        ));
    }
    section
}

pub fn expand(input: &str, skills: &[Skill], enabled: bool) -> Option<Expanded> {
    let input = input.trim();
    if input == "/skills" {
        return Some(Expanded::List(list(skills, enabled)));
    }
    if input == "/skills on" {
        return Some(Expanded::Enable(true));
    }
    if input == "/skills off" {
        return Some(Expanded::Enable(false));
    }
    if input == "/skill" {
        return Some(Expanded::Error("Uso: /skill <nombre> [tarea]".to_string()));
    }
    let rest = input.strip_prefix("/skill ")?.trim();
    let (name, task) = match rest.split_once(char::is_whitespace) {
        Some((name, task)) => (name, task.trim()),
        None => (rest, ""),
    };
    let Some(skill) = skills.iter().find(|skill| skill.name == name) else {
        return Some(Expanded::Error(format!(
            "No existe el skill «{name}». Usa /skills para ver los disponibles."
        )));
    };
    Some(match skill.body() {
        Ok(body) => {
            let task = if task.is_empty() {
                "Aplica el skill al contexto actual."
            } else {
                task
            };
            Expanded::Turn(format!(
                "Usa el skill «{}» para esta tarea.\n\n# Instrucciones del skill\n{body}\n\n# Tarea\n{task}",
                skill.name
            ))
        }
        Err(err) => Expanded::Error(format!("No se pudo leer {}: {err}", skill.path.display())),
    })
}

fn list(skills: &[Skill], enabled: bool) -> String {
    if skills.is_empty() {
        return "No hay skills. Crea <dir>/<nombre>/SKILL.md en ~/.agents/skills o en LIGHT_SKILLS_DIRS."
            .to_string();
    }
    let state = if enabled { "activados" } else { "desactivados" };
    let mut out =
        format!("Skills para el modelo: {state} (/skills on | /skills off).\nSkills disponibles:");
    for skill in skills {
        let manual = if skill.model_invocable {
            ""
        } else {
            " (solo manual)"
        };
        out.push_str(&format!(
            "\n  {}{manual}: {}",
            skill.name,
            truncate(&skill.description, INDEX_DESCRIPTION_CHARS)
        ));
    }
    out
}

struct Frontmatter {
    name: String,
    description: String,
    model_invocable: bool,
}

fn parse_frontmatter(text: &str) -> Option<Frontmatter> {
    let (front, _) = split_frontmatter(text)?;
    let mut name = None;
    let mut description = String::new();
    let mut model_invocable = true;
    for line in front.lines() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        match key.trim() {
            "name" => name = Some(value.to_string()),
            "description" => description = value.to_string(),
            "disable-model-invocation" => model_invocable = value != "true",
            _ => {}
        }
    }
    Some(Frontmatter {
        name: name.filter(|name| !name.is_empty())?,
        description,
        model_invocable,
    })
}

fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let text = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let end = text.find("\n---")?;
    let front = &text[..end];
    let after = &text[end + 4..];
    let body = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after);
    Some((front, body))
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut short: String = text.chars().take(limit).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = env::temp_dir().join(format!("light-skills-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_skill(root: &Path, folder: &str, content: &str) {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), content).unwrap();
    }

    fn sample(name: &str, invocable: bool) -> Skill {
        Skill {
            name: name.to_string(),
            description: format!("desc de {name}"),
            path: PathBuf::from(format!("/skills/{name}/SKILL.md")),
            model_invocable: invocable,
        }
    }

    #[test]
    fn parses_name_description_and_flags_ignoring_nested_keys() {
        let text = "---\nname: demo\ndescription: \"Haz cosas\"\nlicense: MIT\nmetadata:\n  source: x\ndisable-model-invocation: true\n---\n# Cuerpo\n";
        let front = parse_frontmatter(text).unwrap();
        assert_eq!(front.name, "demo");
        assert_eq!(front.description, "Haz cosas");
        assert!(!front.model_invocable);
    }

    #[test]
    fn body_strips_the_frontmatter() {
        let dir = temp_dir("body");
        write_skill(&dir, "demo", "---\nname: demo\n---\n# Cuerpo\ntexto\n");
        let skill = discover(std::slice::from_ref(&dir)).remove(0);
        assert_eq!(skill.body().unwrap(), "# Cuerpo\ntexto\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn discover_skips_invalid_and_duplicate_skills() {
        let first = temp_dir("first");
        let second = temp_dir("second");
        write_skill(&first, "uno", "---\nname: uno\ndescription: primero\n---\n");
        write_skill(&first, "roto", "sin frontmatter");
        write_skill(
            &second,
            "uno-copia",
            "---\nname: uno\ndescription: segundo\n---\n",
        );
        write_skill(&second, "dos", "---\nname: dos\ndescription: otro\n---\n");

        let skills = discover(&[first.clone(), second.clone()]);
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["dos", "uno"]);
        assert_eq!(skills[1].description, "primero");
        fs::remove_dir_all(first).unwrap();
        fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn index_lists_only_model_invocable_skills_with_short_descriptions() {
        let mut long = sample("largo", true);
        long.description = "x".repeat(400);
        let skills = vec![sample("visible", true), sample("manual", false), long];
        let section = index(&skills);
        assert!(section.contains("- visible: desc de visible"));
        assert!(!section.contains("manual"));
        assert!(section.contains('…'));
        assert!(index(&[sample("manual", false)]).is_empty());
    }

    #[test]
    fn skills_command_lists_available_skills() {
        let skills = vec![sample("visible", true), sample("manual", false)];
        match expand("/skills", &skills, false) {
            Some(Expanded::List(text)) => {
                assert!(text.contains("visible: desc de visible"));
                assert!(text.contains("manual (solo manual)"));
            }
            _ => panic!("expected a list"),
        }
    }

    #[test]
    fn skills_on_and_off_toggle_the_model_index() {
        let skills = vec![sample("demo", true)];
        assert!(matches!(
            expand("/skills on", &skills, false),
            Some(Expanded::Enable(true))
        ));
        assert!(matches!(
            expand("/skills off", &skills, true),
            Some(Expanded::Enable(false))
        ));
    }

    #[test]
    fn skill_command_builds_a_turn_with_the_body_and_task() {
        let dir = temp_dir("expand");
        write_skill(
            &dir,
            "demo",
            "---\nname: demo\ndescription: d\n---\nPASO 1\n",
        );
        let skills = discover(std::slice::from_ref(&dir));
        match expand("/skill demo revisa main.rs", &skills, false) {
            Some(Expanded::Turn(message)) => {
                assert!(message.contains("PASO 1"));
                assert!(!message.contains("name: demo"));
                assert!(message.ends_with("# Tarea\nrevisa main.rs"));
            }
            _ => panic!("expected a turn"),
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_skill_is_an_error_and_plain_text_is_ignored() {
        let skills = vec![sample("demo", true)];
        assert!(matches!(
            expand("/skill nope", &skills, false),
            Some(Expanded::Error(_))
        ));
        assert!(expand("hola", &skills, false).is_none());
        assert!(expand("/skillsx", &skills, false).is_none());
    }
}
