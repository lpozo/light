use crate::paths;
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

const INDEX_DESCRIPTION_CHARS: usize = 160;
const LIST_DESCRIPTION_CHARS: usize = 60;
const LOCAL_DIR: &str = ".agents/skills";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Global,
    Local,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Off,
    Global,
    Local,
    All,
}

impl Scope {
    pub fn parse(text: &str) -> Option<Scope> {
        match text {
            "global" => Some(Scope::Global),
            "local" => Some(Scope::Local),
            "all" => Some(Scope::All),
            _ => None,
        }
    }

    fn includes(self, origin: Origin) -> bool {
        match self {
            Scope::Off => false,
            Scope::Global => origin == Origin::Global,
            Scope::Local => origin == Origin::Local,
            Scope::All => true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub model_invocable: bool,
    pub origin: Origin,
}

pub enum Expanded {
    List(String),
    Enable(BTreeSet<String>),
    Turn(String),
    Error(String),
}

pub fn default_sources() -> Vec<(Origin, PathBuf)> {
    let mut sources = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        sources.push((Origin::Local, cwd.join(LOCAL_DIR)));
    }
    let global: Vec<PathBuf> = match env::var("LIGHT_SKILLS_DIRS") {
        Ok(value) => value
            .split(':')
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .collect(),
        Err(_) => paths::home_file(".agents/skills")
            .map(|dir| vec![dir])
            .unwrap_or_default(),
    };
    sources.extend(global.into_iter().map(|dir| (Origin::Global, dir)));
    sources
}

pub fn scope_from_args(args: &[String]) -> Result<Scope, String> {
    let Some(arg) = args.iter().find(|arg| arg.starts_with("--skills")) else {
        return Ok(Scope::Off);
    };
    if arg == "--skills" {
        return Ok(Scope::All);
    }
    match arg.strip_prefix("--skills=") {
        Some(name) => Scope::parse(name).ok_or_else(|| {
            format!("--skills: ámbito desconocido «{name}» (usa global, local o all)")
        }),
        None => Err(format!("argumento desconocido: {arg}")),
    }
}

pub fn discover(sources: &[(Origin, PathBuf)]) -> Vec<Skill> {
    let mut skills: Vec<Skill> = Vec::new();
    for (origin, dir) in sources {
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
                origin: *origin,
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

pub fn names_in(skills: &[Skill], scope: Scope) -> BTreeSet<String> {
    skills
        .iter()
        .filter(|skill| skill.model_invocable && scope.includes(skill.origin))
        .map(|skill| skill.name.clone())
        .collect()
}

pub fn index(skills: &[Skill], enabled: &BTreeSet<String>) -> String {
    let listed: Vec<&Skill> = skills
        .iter()
        .filter(|skill| skill.model_invocable && enabled.contains(&skill.name))
        .collect();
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

pub fn expand(input: &str, skills: &[Skill], enabled: &BTreeSet<String>) -> Option<Expanded> {
    let input = input.trim();
    if input == "/skills" {
        return Some(Expanded::List(list(skills, enabled)));
    }
    if let Some(args) = input
        .strip_prefix("/skills on")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(change(skills, enabled, args, true));
    }
    if let Some(args) = input
        .strip_prefix("/skills off")
        .filter(|args| args.is_empty() || args.starts_with(' '))
    {
        return Some(change(skills, enabled, args, false));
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

fn change(skills: &[Skill], enabled: &BTreeSet<String>, args: &str, on: bool) -> Expanded {
    let words: Vec<&str> = args.split_whitespace().collect();
    if words.is_empty() {
        return Expanded::Enable(if on {
            names_in(skills, Scope::All)
        } else {
            BTreeSet::new()
        });
    }
    let mut names = enabled.clone();
    for word in words {
        let chosen = match Scope::parse(word) {
            Some(scope) => names_in(skills, scope),
            None => match skills.iter().find(|skill| skill.name == word) {
                Some(skill) if skill.model_invocable => BTreeSet::from([word.to_string()]),
                Some(_) => return Expanded::Error(format!("«{word}» solo se usa con /skill.")),
                None => {
                    return Expanded::Error(format!(
                        "No existe el skill «{word}». Usa /skills para ver los disponibles."
                    ));
                }
            },
        };
        if on {
            names.extend(chosen);
        } else {
            for name in &chosen {
                names.remove(name);
            }
        }
    }
    Expanded::Enable(names)
}

fn list(skills: &[Skill], enabled: &BTreeSet<String>) -> String {
    if skills.is_empty() {
        return "No hay skills. Crea <nombre>/SKILL.md en ./.agents/skills, ~/.agents/skills o en LIGHT_SKILLS_DIRS."
            .to_string();
    }
    let mut out = format!(
        "Skills activos para el modelo: {}.\nCambia con /skills on|off [global|local|all|nombre...].",
        enabled.len()
    );
    for (origin, title) in [(Origin::Local, "Locales"), (Origin::Global, "Globales")] {
        let group: Vec<&Skill> = skills.iter().filter(|s| s.origin == origin).collect();
        if group.is_empty() {
            continue;
        }
        let labels: Vec<String> = group
            .iter()
            .map(|skill| {
                if skill.model_invocable {
                    skill.name.clone()
                } else {
                    format!("{} (solo /skill)", skill.name)
                }
            })
            .collect();
        let width = labels
            .iter()
            .map(|label| label.chars().count())
            .max()
            .unwrap_or(0);
        out.push_str(&format!("\n\n{title}"));
        for (skill, label) in group.iter().zip(&labels) {
            let mark = if skill.model_invocable && enabled.contains(&skill.name) {
                "*"
            } else {
                " "
            };
            out.push_str(&format!(
                "\n{mark} {label:<width$}  {}",
                truncate(&skill.description, LIST_DESCRIPTION_CHARS)
            ));
        }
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
    let head: String = text.chars().take(limit.saturating_sub(1)).collect();
    let cut = head.rfind(' ').filter(|&at| at > 0).unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end())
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
            origin: Origin::Global,
        }
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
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
        let skill = discover(&[(Origin::Global, dir.clone())]).remove(0);
        assert_eq!(skill.body().unwrap(), "# Cuerpo\ntexto\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn discover_skips_invalid_and_duplicate_skills_and_local_wins() {
        let local = temp_dir("local");
        let global = temp_dir("global");
        write_skill(&local, "uno", "---\nname: uno\ndescription: primero\n---\n");
        write_skill(&local, "roto", "sin frontmatter");
        write_skill(
            &global,
            "uno-copia",
            "---\nname: uno\ndescription: segundo\n---\n",
        );
        write_skill(&global, "dos", "---\nname: dos\ndescription: otro\n---\n");

        let skills = discover(&[
            (Origin::Local, local.clone()),
            (Origin::Global, global.clone()),
        ]);
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["dos", "uno"]);
        assert_eq!(skills[1].description, "primero");
        assert_eq!(skills[1].origin, Origin::Local);
        assert_eq!(skills[0].origin, Origin::Global);
        fs::remove_dir_all(local).unwrap();
        fs::remove_dir_all(global).unwrap();
    }

    #[test]
    fn index_lists_only_model_invocable_skills_with_short_descriptions() {
        let mut long = sample("largo", true);
        long.description = "x".repeat(400);
        let skills = vec![sample("visible", true), sample("manual", false), long];
        let section = index(&skills, &names_in(&skills, Scope::All));
        assert!(section.contains("- visible: desc de visible"));
        assert!(!section.contains("manual"));
        assert!(section.contains('…'));
        assert!(index(&[sample("manual", false)], &set(&["manual"])).is_empty());
    }

    #[test]
    fn index_lists_only_the_enabled_skills() {
        let skills = vec![sample("demo", true), sample("otro", true)];
        assert!(index(&skills, &BTreeSet::new()).is_empty());
        let only = index(&skills, &set(&["demo"]));
        assert!(only.contains("- demo:") && !only.contains("- otro:"));
    }

    #[test]
    fn names_in_follows_the_scope_and_skips_manual_skills() {
        let mut local = sample("local", true);
        local.origin = Origin::Local;
        let skills = vec![sample("global", true), local, sample("manual", false)];
        assert_eq!(names_in(&skills, Scope::Off), set(&[]));
        assert_eq!(names_in(&skills, Scope::Local), set(&["local"]));
        assert_eq!(names_in(&skills, Scope::Global), set(&["global"]));
        assert_eq!(names_in(&skills, Scope::All), set(&["global", "local"]));
    }

    #[test]
    fn skills_command_lists_available_skills_with_their_origin() {
        let mut local = sample("propio", true);
        local.origin = Origin::Local;
        let skills = vec![sample("visible", true), sample("manual", false), local];
        match expand("/skills", &skills, &set(&["visible"])) {
            Some(Expanded::List(text)) => {
                assert!(text.contains("activos para el modelo: 1"));
                assert!(
                    text.lines()
                        .any(|l| l.starts_with("* visible") && l.ends_with("desc de visible"))
                );
                assert!(text.contains("Locales\n  propio"));
                assert!(text.contains("Globales\n"));
                assert!(text.contains("manual (solo /skill)  desc de manual"));
            }
            _ => panic!("expected a list"),
        }
    }

    #[test]
    fn skills_on_and_off_take_scopes_or_names() {
        let mut local = sample("local", true);
        local.origin = Origin::Local;
        let skills = vec![sample("demo", true), local, sample("manual", false)];
        let names = |input, enabled: &BTreeSet<String>| match expand(input, &skills, enabled) {
            Some(Expanded::Enable(names)) => names,
            _ => panic!("expected an enable for {input}"),
        };
        assert_eq!(names("/skills on", &set(&[])), set(&["demo", "local"]));
        assert_eq!(
            names("/skills on demo", &set(&["local"])),
            set(&["demo", "local"])
        );
        assert_eq!(names("/skills on global", &set(&[])), set(&["demo"]));
        assert_eq!(
            names("/skills off local", &set(&["demo", "local"])),
            set(&["demo"])
        );
        assert_eq!(names("/skills off", &set(&["demo", "local"])), set(&[]));
        assert!(matches!(
            expand("/skills on nope", &skills, &set(&[])),
            Some(Expanded::Error(_))
        ));
        assert!(matches!(
            expand("/skills on manual", &skills, &set(&[])),
            Some(Expanded::Error(_))
        ));
        assert!(expand("/skillsx", &skills, &set(&[])).is_none());
    }

    #[test]
    fn skills_flag_parses_the_scope() {
        assert_eq!(scope_from_args(&args(&["--plain"])), Ok(Scope::Off));
        assert_eq!(scope_from_args(&args(&["--skills"])), Ok(Scope::All));
        assert_eq!(
            scope_from_args(&args(&["--skills=local"])),
            Ok(Scope::Local)
        );
        assert!(scope_from_args(&args(&["--skills=x"])).is_err());
    }

    #[test]
    fn skill_command_builds_a_turn_with_the_body_and_task() {
        let dir = temp_dir("expand");
        write_skill(
            &dir,
            "demo",
            "---\nname: demo\ndescription: d\n---\nPASO 1\n",
        );
        let skills = discover(&[(Origin::Global, dir.clone())]);
        match expand("/skill demo revisa main.rs", &skills, &set(&[])) {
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
            expand("/skill nope", &skills, &set(&[])),
            Some(Expanded::Error(_))
        ));
        assert!(expand("hola", &skills, &set(&[])).is_none());
        assert!(expand("/skillsx", &skills, &set(&[])).is_none());
    }
}
