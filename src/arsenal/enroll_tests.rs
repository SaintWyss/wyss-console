use super::*;
use std::{cell::RefCell, path::PathBuf};

struct Fake<'a> {
    output: String,
    calls: RefCell<Vec<(Vec<String>, Value)>>,
    /// What happens on disk while the model answers.
    meanwhile: Box<dyn Fn() + 'a>,
}
impl Runner for Fake<'_> {
    fn run(&self, args: &[&str], input: &[u8], _: &Arc<AtomicBool>) -> Result<Vec<u8>, Failure> {
        self.calls.borrow_mut().push((args.iter().map(|a| a.to_string()).collect(), serde_json::from_slice(input).unwrap()));
        (self.meanwhile)();
        Ok(self.output.clone().into_bytes())
    }
}
fn fake<'a>(output: String) -> Fake<'a> {
    Fake { output, calls: RefCell::default(), meanwhile: Box::new(|| {}) }
}

fn words(title: &str) -> Value {
    json!({"title": title, "type": "Skill", "duties": ["Una cosa."], "works_with": [["`git`", "Leer."]], "automatic": "Siempre.",
        "uses": [["Probar", "`/nueva`", "Algo"]], "steps": ["Pedila."], "reads": "Texto."})
}
fn reply() -> Value {
    json!({"theme": "testing", "es": words("Prueba cosas"), "en": words("Tests things"),
        "join": [{"case": "revisar-codigo", "command": "/nueva", "delivers": "Lista"}, {"case": "no-existe", "command": "x", "delivers": "y"}],
        "cases": [{"title": "Diseñar pruebas", "command": "/nueva", "delivers": "Pruebas"}, {"title": "Malo: `rm`", "command": "x", "delivers": "y"}]})
}
fn subject() -> Subject {
    Subject {
        pending: Pending {
            key: "skill/nueva".into(),
            name: "nueva".into(),
            places: vec![("claude_code", "~/.claude/skills/nueva".into()), ("codex", "~/.agents/skills/nueva".into())],
            description: "Prueba".into(),
            id: "x".into(),
        },
        body: "Texto de la skill".into(),
        files: vec![],
    }
}
const CASES: &str = r#"{"version":1,"cases":[{"id":"revisar-codigo","group":"Código","title":"Revisar código","options":[{"key":"skill/otra","command":"/otra","delivers":"Informe"}]}]}"#;
const CHOICES: &str = r#"{"version":1,"chosen":{"revisar-codigo":{"key":"skill/otra","title":"Revisar código"}}}"#;

fn dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!("arsenal-enroll-{}", uuid::Uuid::new_v4().simple()));
    store::private_dir(&path).unwrap();
    std::fs::write(path.join(cases::CASES), CASES).unwrap();
    std::fs::write(path.join(cases::CHOICES), CHOICES).unwrap();
    path
}
fn go(directory: &Path, runner: &Fake) -> Result<(), Failure> {
    run(directory, &subject(), &Arc::new(AtomicBool::new(false)), runner)
}
fn snapshot(directory: &Path) -> Vec<Option<Vec<u8>>> {
    [order::FILE, cases::CASES, cases::CHOICES, sheet::FILE, sheet::FILE_EN].iter().map(|name| std::fs::read(directory.join(name)).ok()).collect()
}

#[test]
fn a_new_skill_gets_group_cases_and_both_sheets_and_the_owners_choice_stays() {
    let directory = dir();
    let runner = fake(reply().to_string());
    go(&directory, &runner).unwrap();
    assert_eq!(order::read_all(&directory).items["skill/nueva"].theme, "testing");
    let (es, en) = (sheet::read(&directory, false), sheet::read(&directory, true));
    assert_eq!((es["skill/nueva"].title.as_str(), es["skill/nueva"].group.as_str()), ("Prueba cosas", "Pruebas"));
    assert_eq!((en["skill/nueva"].title.as_str(), en["skill/nueva"].group.as_str()), ("Tests things", "Testing"));
    let manual = &es["skill/nueva"].sections.iter().find(|s| s.heading == "Activación").unwrap().rows[1][1];
    assert_eq!(manual, "`/nueva` en Claude Code, `$nueva` en Codex.");
    let all = cases::read(&directory);
    assert_eq!(all.iter().map(|c| (c.id.as_str(), c.options.len())).collect::<Vec<_>>(), [("revisar-codigo", 2), ("disenar-pruebas", 1)]);
    // The owner's choice is untouched and still applies.
    assert_eq!(std::fs::read_to_string(directory.join(cases::CHOICES)).unwrap(), CHOICES);
    assert_eq!(cases::used(&all[0], &cases::chosen(&directory)).unwrap().key, "skill/otra");
    let (args, input) = runner.calls.borrow()[0].clone();
    assert_eq!(args[..args.len() - 1].iter().map(String::as_str).collect::<Vec<_>>(), {
        let mut wanted = ARGS_PREFIX.to_vec();
        wanted[9] = MODEL;
        wanted
    });
    assert_eq!(input["skill"]["text"], "Texto de la skill");
    // Again, as after a failure half way: nothing is repeated.
    let before = snapshot(&directory);
    go(&directory, &runner).unwrap();
    assert_eq!(snapshot(&directory), before);
    // One sheet lost and other words for the same tasks: only the sheet comes back.
    std::fs::remove_file(directory.join(sheet::FILE_EN)).unwrap();
    let mut other = reply();
    other["cases"][0]["title"] = json!("Armar pruebas");
    go(&directory, &fake(other.to_string())).unwrap();
    assert_eq!(snapshot(&directory), before);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_bad_reply_or_an_unreadable_file_writes_nothing() {
    let directory = dir();
    let before = snapshot(&directory);
    let mut secret = reply();
    secret["es"]["reads"] = json!("password=Sup3rS3cretValue99xZ");
    let mut group = reply();
    group["theme"] = json!("otro");
    let mut long = reply();
    long["en"]["title"] = json!("x".repeat(121));
    for bad in [secret.to_string(), group.to_string(), long.to_string(), "no".into(), "} {".into(), "{}".into()] {
        assert_eq!(go(&directory, &fake(bad.clone())), Err(Failure::Output), "{bad}");
        assert_eq!(snapshot(&directory), before);
    }
    for name in [order::FILE, cases::CASES, sheet::FILE, sheet::FILE_EN] {
        let kept = std::fs::read(directory.join(name)).ok();
        std::fs::write(directory.join(name), r#"{"version":2,"nuevo":1}"#).unwrap();
        let before = snapshot(&directory);
        assert_eq!(go(&directory, &fake(reply().to_string())), Err(Failure::Storage), "{name}");
        assert_eq!(snapshot(&directory), before);
        match kept {
            Some(bytes) => std::fs::write(directory.join(name), bytes).unwrap(),
            None => std::fs::remove_file(directory.join(name)).unwrap(),
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn what_a_synchronization_brings_while_the_model_answers_wins() {
    let directory = dir();
    let mut runner = fake(reply().to_string());
    let path = directory.clone();
    runner.meanwhile = Box::new(move || {
        std::fs::write(path.join(order::FILE), r#"{"version":1,"items":{"skill/nueva":{"theme":"security","task":"security","summary":"De la otra PC"}}}"#).unwrap();
        std::fs::write(path.join(sheet::FILE), r#"{"version":1,"sheets":{"skill/nueva":{"title":"De la otra PC","group":"Seguridad","sections":[]},"skill/otra":{"title":"Otra","group":"Seguridad","sections":[]}}}"#).unwrap();
    });
    go(&directory, &runner).unwrap();
    assert_eq!(order::read_all(&directory).items["skill/nueva"].summary, "De la otra PC");
    let es = sheet::read(&directory, false);
    assert_eq!((es["skill/nueva"].title.as_str(), es.len()), ("De la otra PC", 2));
    // What was missing goes to the group that won.
    assert_eq!(sheet::read(&directory, true)["skill/nueva"].group, "Security");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn only_the_owners_own_skills_without_a_sheet_are_pending() {
    let entry = |name: &str, tool: &'static str, kind: &'static str, set: &str| guide::GuideEntry {
        id: format!("{tool}/{kind}/{set}/{name}"),
        tool,
        kind,
        name: name.into(),
        description: "d".into(),
        argument_hint: None,
        set: set.into(),
        origin: format!("~/{tool}/{name}/SKILL.md"),
        linked_to: None,
        scope: None,
        codex_differs: false,
        unreadable: None,
        description_cut: false,
        description_es: None,
    };
    let guide = Guide {
        entries: vec![
            entry("nueva", "claude_code", "skill", "mine"),
            entry("nueva", "codex", "skill", "mine"),
            entry("agente", "claude_code", "agent", "mine"),
            entry("de-plugin", "claude_code", "skill", "plugin:x"),
            entry("lista", "codex", "skill", "mine"),
        ],
        sets: vec![],
        ..Default::default()
    };
    let directory = dir();
    let done = r#"{"version":1,"sheets":{"skill/lista":{"title":"Lista","group":"x","sections":[]}}}"#;
    std::fs::write(directory.join(sheet::FILE), done).unwrap();
    let keys = |found: Vec<Pending>| found.into_iter().map(|p| (p.key, p.places.len())).collect::<Vec<_>>();
    assert_eq!(keys(pending(&directory, &guide).unwrap()), [("skill/nueva".into(), 2), ("skill/lista".into(), 1)], "a missing language is pending");
    std::fs::write(directory.join(sheet::FILE_EN), done).unwrap();
    let found = pending(&directory, &guide).unwrap();
    assert_eq!(found[0].places[0].1, "~/claude_code/nueva");
    assert_eq!(keys(found), [("skill/nueva".into(), 2)]);
    std::fs::write(directory.join(sheet::FILE), "roto").unwrap();
    assert_eq!(pending(&directory, &guide), Err(Failure::Storage), "an unreadable file does not make everything new");
    std::fs::remove_dir_all(directory).unwrap();
}
/// `key` is where a case names its entry, not a secret: read as one, these files never reached the
/// owner's other computers.
#[test]
fn the_entry_a_case_names_is_not_taken_for_a_secret() {
    metadata::valid(cases::CASES, CASES.as_bytes()).unwrap();
    metadata::valid(cases::CHOICES, CHOICES.as_bytes()).unwrap();
    let token = CASES.replace("Informe", "password=Sup3rS3cretValue99xZ");
    assert!(metadata::valid(cases::CASES, token.as_bytes()).is_err());
}
