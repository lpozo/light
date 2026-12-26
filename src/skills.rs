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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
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

    pub fn label(self) -> &'static str {
        match self {
            Scope::Off => "desactivados",
            Scope::Global => "globales",
            Scope::Local => "locales",
            Scope::All => "globales y locales",
        }
    }

    pub fn enabled(self) -> bool {
        self != Scope::Off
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
    Enable(Scope),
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
        Err(_) => env::var_os("HOME")
            .map(|home| vec![PathBuf::from(home).join(".agents/skills")])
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

pub fn index(skills: &[Skill], scope: Scope) -> String {
    let listed: Vec<&Skill> = skills
        .iter()
        .filter(|s| s.model_invocable && scope.includes(s.origin))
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

pub fn expand(input: &str, skills: &[Skill], scope: Scope) -> Option<Expanded> {
    let input = input.trim();
    if input == "/skills" {
        return Some(Expanded::List(list(skills, scope)));
    }
    if input == "/skills off" {
        return Some(Expanded::Enable(Scope::Off));
    }
    if let Some(rest) = input.strip_prefix("/skills on") {
        return Some(match rest.trim() {
            "" => Expanded::Enable(Scope::All),
            name => match Scope::parse(name) {
                Some(scope) => Expanded::Enable(scope),
                None => Expanded::Error(format!("Uso: /skills on [global|local|all], no «{name}»")),
            },
        });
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

fn list(skills: &[Skill], scope: Scope) -> String {
    if skills.is_empty() {
        return "No hay skills. Crea <nombre>/SKILL.md en ./.agents/skills, ~/.agents/skills o en LIGHT_SKILLS_DIRS."
            .to_string();
    }
    let mut out = format!(
        "Skills para el modelo: {}.\nCambia con /skills on [global|local|all] o /skills off.",
        scope.label()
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
            out.push_str(&format!(
                "\n  {label:<width$}  {}",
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
        let section = index(&skills, Scope::All);
        assert!(section.contains("- visible: desc de visible"));
        assert!(!section.contains("manual"));
        assert!(section.contains('…'));
        assert!(index(&[sample("manual", false)], Scope::All).is_empty());
    }

    #[test]
    fn index_respects_the_scope() {
        let mut local = sample("local", true);
        local.origin = Origin::Local;
        let skills = vec![sample("global", true), local];
        assert!(index(&skills, Scope::Off).is_empty());
        let only_local = index(&skills, Scope::Local);
        assert!(only_local.contains("- local:") && !only_local.contains("- global:"));
        let only_global = index(&skills, Scope::Global);
        assert!(only_global.contains("- global:") && !only_global.contains("- local:"));
        let both = index(&skills, Scope::All);
        assert!(both.contains("- global:") && both.contains("- local:"));
    }

    #[test]
    fn skills_command_lists_available_skills_with_their_origin() {
        let mut local = sample("propio", true);
        local.origin = Origin::Local;
        let skills = vec![sample("visible", true), sample("manual", false), local];
        match expand("/skills", &skills, Scope::Off) {
            Some(Expanded::List(text)) => {
                assert!(text.contains("desactivados"));
                assert!(text.contains("Locales\n  propio"));
                assert!(text.contains("Globales\n"));
                assert!(
                    text.lines()
                        .any(|l| l.starts_with("  visible") && l.ends_with("desc de visible"))
                );
                assert!(text.contains("manual (solo /skill)  desc de manual"));
            }
            _ => panic!("expected a list"),
        }
    }

    #[test]
    fn skills_on_and_off_take_an_optional_scope() {
        let skills = vec![sample("demo", true)];
        assert!(matches!(
            expand("/skills on", &skills, Scope::Off),
            Some(Expanded::Enable(Scope::All))
        ));
        assert!(matches!(
            expand("/skills on local", &skills, Scope::Off),
            Some(Expanded::Enable(Scope::Local))
        ));
        assert!(matches!(
            expand("/skills on global", &skills, Scope::All),
            Some(Expanded::Enable(Scope::Global))
        ));
        assert!(matches!(
            expand("/skills off", &skills, Scope::All),
            Some(Expanded::Enable(Scope::Off))
        ));
        assert!(matches!(
            expand("/skills on nope", &skills, Scope::Off),
            Some(Expanded::Error(_))
        ));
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
        match expand("/skill demo revisa main.rs", &skills, Scope::Off) {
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
            expand("/skill nope", &skills, Scope::Off),
            Some(Expanded::Error(_))
        ));
        assert!(expand("hola", &skills, Scope::Off).is_none());
        assert!(expand("/skillsx", &skills, Scope::Off).is_none());
    }
}
