//! The owner's skills by when each agent last used them, and the way to take out the ones left over.
use wyss_console::arsenal::retire::{self, Moved};

use super::*;

/// What is on in this page; it stays while the Arsenal is open.
#[derive(Default)]
pub struct Choice {
    by_date: bool,
    marked: BTreeSet<String>,
    failure: Option<&'static str>,
    /// What Codex used was read once: from then on it takes no time.
    read: bool,
}

thread_local! {
    /// The last ones taken out, to put them back: however many times the page is drawn again.
    static GONE: RefCell<Option<(usize, Vec<Moved>)>> = const { RefCell::new(None) };
}

/// Days without use after which a skill reads as left over.
const LONG: u64 = 30;

#[derive(Debug, Clone, PartialEq)]
struct Skill {
    name: String,
    title: String,
    /// Days since each agent used it, and whether the agent has it.
    claude: (Option<u64>, bool),
    codex: (Option<u64>, bool),
    /// Days since it was put there.
    installed: Option<u64>,
}

impl Skill {
    fn last(&self) -> Option<u64> {
        self.claude.0.into_iter().chain(self.codex.0).min()
    }
    fn recent(&self) -> bool {
        self.last().is_some_and(|days| days <= LONG)
    }
    fn old(&self) -> bool {
        self.last().is_some_and(|days| days > LONG)
    }
}

/// The skills the owner can take out, by group in tree order; in each, the latest used first.
fn skills(data: &Data, codex: &BTreeMap<String, u64>, env: &Environment, today: u64) -> Vec<(String, Vec<Skill>)> {
    let mut groups = Vec::new();
    for theme in &data.arsenal.themes {
        let mut list: Vec<Skill> = theme.bands.iter().flat_map(|band| &band.items).filter_map(|&index| {
            let item = &data.arsenal.items[index];
            let place = retire::places(env, &item.name).into_iter().next().filter(|_| item.kind == "skill")?;
            let since = |day: Option<&u64>| day.map(|day| today.saturating_sub(*day));
            let installed = std::fs::symlink_metadata(place).ok()
                .and_then(|meta| meta.created().or_else(|_| meta.modified()).ok())
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map(|at| arsenal::used::local_day(at.as_secs(), offset()));
            Some(Skill {
                title: data.sheets.get(&item.key).map_or_else(|| short_description(item), |sheet| sheet.title.clone()),
                claude: (since(item.recorded.iter().filter_map(|name| data.used.get(name)).max()), item.tools.contains("claude_code")),
                codex: (since(codex.get(&item.name)), item.tools.contains("codex")),
                installed: since(installed.as_ref()),
                name: item.name.clone(),
            })
        }).collect();
        list.sort_by_key(|skill| (skill.last().unwrap_or(u64::MAX), skill.name.to_lowercase()));
        if !list.is_empty() { groups.push((theme.name.clone(), list)); }
    }
    groups
}

fn ago(days: u64) -> String {
    match days {
        0 => tr("today"),
        1 => tr("yesterday"),
        _ => trf("{days} d ago", &[("days", &days.to_string())]),
    }
}

/// How many of these blocks go in the first column, one at least, for both to end as level as they can.
fn level(sizes: &[usize]) -> usize {
    let total: usize = sizes.iter().sum();
    (1..=sizes.len()).min_by_key(|&cut| (2 * sizes[..cut].iter().sum::<usize>()).abs_diff(total)).unwrap_or(0)
}

/// By category or by date, at the end of the tab bar.
pub fn order(data: &Rc<Data>, content: &gtk::Box, selection: &Selection) -> gtk::Box {
    let row = horizontal(0);
    row.add_css_class("linked");
    row.add_css_class("agent-filter");
    row.set_hexpand(true);
    row.set_halign(gtk::Align::End);
    let by_date = selection.borrow().usage.by_date;
    let category = gtk::ToggleButton::with_label(&tr("Category"));
    let date = gtk::ToggleButton::with_label(&tr("Date"));
    date.set_group(Some(&category));
    category.set_active(!by_date);
    date.set_active(by_date);
    row.append(&category);
    row.append(&date);
    let (content, data, selection) = (content.downgrade(), data.clone(), selection.clone());
    date.connect_toggled(move |date| {
        selection.borrow_mut().usage.by_date = date.is_active();
        refresh(&content, &data, &selection);
    });
    row
}

fn mark(skill: &Skill, selection: &Selection, changed: &Rc<dyn Fn()>) -> gtk::CheckButton {
    let check = gtk::CheckButton::new();
    check.set_active(selection.borrow().usage.marked.contains(&skill.name));
    check.set_hexpand(true);
    let (name, selection, changed) = (skill.name.clone(), selection.clone(), changed.clone());
    check.connect_toggled(move |check| {
        {
            let marked = &mut selection.borrow_mut().usage.marked;
            if check.is_active() { marked.insert(name.clone()); } else { marked.remove(&name); }
        }
        changed();
    });
    check
}

fn end(text: &str, class: &str) -> gtk::Label {
    let label = single_line(text, class);
    label.set_xalign(1.);
    label.set_size_request(118, -1);
    label
}

/// The title of a block with a column for each agent.
fn heading(title: &str, agents: bool) -> gtk::Box {
    let row = horizontal(12);
    row.add_css_class("use-heading");
    let title = single_line(title, "fold-title");
    title.set_hexpand(true);
    row.append(&title);
    if agents {
        for agent in ["claude_code", "codex"] { row.append(&end(tool_name(agent), "hint")); }
    }
    row
}

/// One skill with its day in each agent. Without `check` it only tells.
fn line(skill: &Skill, check: Option<gtk::CheckButton>) -> gtk::Box {
    let row = horizontal(12);
    row.add_css_class("use-row");
    row.set_tooltip_text(Some(&skill.title));
    match check {
        Some(check) => {
            check.set_child(Some(&single_line(&skill.name, "row-name")));
            row.append(&check);
        }
        None => {
            let name = single_line(&skill.name, "row-name");
            name.set_hexpand(true);
            row.append(&name);
        }
    }
    for (days, has) in [skill.claude, skill.codex] {
        row.append(&match days {
            Some(days) => end(&ago(days), if skill.old() { "use-old" } else { "use-day" }),
            None => end(&tr(if has { t!("not used") } else { t!("not installed") }), "hint"),
        });
    }
    row
}

/// One left over, with what it is for.
fn leftover(skill: &Skill, check: gtk::CheckButton) -> gtk::Box {
    let (row, text) = (horizontal(12), vertical(0));
    row.add_css_class("use-row");
    row.add_css_class("use-left");
    text.append(&single_line(&skill.name, "row-name"));
    text.append(&single_line(&skill.title, "row-line"));
    check.set_child(Some(&text));
    row.append(&check);
    let when = match (skill.last(), skill.installed) {
        (Some(days), _) => ago(days),
        (None, Some(0)) => tr("Installed today"),
        (None, Some(days)) => trf("Installed {days} d ago", &[("days", &days.to_string())]),
        (None, None) => String::new(),
    };
    row.append(&end(&when, "hint"));
    row
}

pub fn page(data: &Rc<Data>, content: &gtk::Box, selection: &Selection) -> gtk::ScrolledWindow {
    let codex = data.used_codex.borrow();
    let Some(codex) = codex.as_ref() else {
        read(data, content, selection);
        let wait = tr(if selection.borrow().usage.read { "" } else { t!("Reading when each one was used…") });
        return scroll(&label(&wait, "detail-empty"));
    };
    let groups = Environment::from_process(None).map(|env| skills(data, codex, &env, today())).unwrap_or_default();
    {
        // Nothing is taken out that this view does not show marked: by date, the ones used lately have no mark.
        let usage = &mut selection.borrow_mut().usage;
        let names: BTreeSet<&String> = groups.iter().flat_map(|(_, list)| list)
            .filter(|skill| !usage.by_date || !skill.recent()).map(|skill| &skill.name).collect();
        usage.marked.retain(|name| names.contains(name));
    }
    let columns = horizontal(56);
    columns.set_homogeneous(true);
    columns.add_css_class("use");
    let (left, right) = (vertical(0), vertical(0));
    columns.append(&left);
    columns.append(&right);
    let foot = horizontal(16);
    foot.add_css_class("use-foot");
    let changed: Rc<dyn Fn()> = {
        let (foot, content, selection) = (foot.downgrade(), content.downgrade(), selection.clone());
        Rc::new(move || if let Some(foot) = foot.upgrade() { actions(&foot, &content, &selection) })
    };
    let check = |skill: &Skill| mark(skill, selection, &changed);
    if groups.is_empty() {
        left.append(&label(&tr("No skills of your own yet."), "detail-empty"));
    } else if selection.borrow().usage.by_date {
        let mut all: Vec<&Skill> = groups.iter().flat_map(|(_, list)| list).collect();
        all.sort_by_key(|skill| (skill.last().unwrap_or(u64::MAX), skill.name.to_lowercase()));
        let (recent, rest): (Vec<&Skill>, Vec<&Skill>) = all.into_iter().partition(|skill| skill.recent());
        left.append(&heading(&tr("Used this month"), true));
        for skill in recent { left.append(&line(skill, None)); }
        let (old, never): (Vec<&Skill>, Vec<&Skill>) = rest.into_iter().partition(|skill| skill.old());
        for (title, list) in [(t!("More than a month ago"), old), (t!("No recorded use"), never)] {
            if list.is_empty() { continue; }
            right.append(&heading(&tr(title), false));
            for skill in list { right.append(&leftover(skill, check(skill))); }
        }
    } else {
        let areas = areas(&groups);
        let sizes: Vec<usize> = areas.iter().map(|(.., inside)| 2 + inside.iter().map(|&index| groups[index].1.len()).sum::<usize>()).collect();
        let cut = level(&sizes);
        for (number, (_, name, inside)) in areas.iter().enumerate() {
            let column = if number < cut { &left } else { &right };
            column.append(&heading(name, number == 0 || number == cut));
            let mut list: Vec<&Skill> = inside.iter().flat_map(|&index| &groups[index].1).collect();
            list.sort_by_key(|skill| (skill.last().unwrap_or(u64::MAX), skill.name.to_lowercase()));
            for skill in list { column.append(&line(skill, Some(check(skill)))); }
        }
    }
    right.append(&foot);
    actions(&foot, &content.downgrade(), selection);
    scroll(&columns)
}

/// Reads what Codex used and draws the page with it, if it is still the one on.
fn read(data: &Rc<Data>, content: &gtk::Box, selection: &Selection) {
    let (content, data, selection) = (content.downgrade(), data.clone(), selection.clone());
    glib::spawn_future_local(async move {
        let days = gio::spawn_blocking(|| Environment::from_process(None).map(|env| arsenal::used::codex(&env, offset()))).await.ok().flatten().unwrap_or_default();
        *data.used_codex.borrow_mut() = Some(days);
        selection.borrow_mut().usage.read = true;
        if selection.borrow().page == Page::Usage { refresh(&content, &data, &selection); }
    });
}

/// The button that takes out what is marked, or the way back after it.
fn actions(foot: &gtk::Box, content: &glib::WeakRef<gtk::Box>, selection: &Selection) {
    clear(foot);
    let view = selection.borrow();
    let (marked, gone) = (view.usage.marked.len(), GONE.with_borrow(|gone| gone.as_ref().map(|(count, _)| *count)));
    if let Some(gone) = gone.filter(|_| marked == 0) {
        foot.append(&single_line(&count(gone, [t!("{count} skill was taken out"), t!("{count} skills were taken out")]), "hint"));
        let undo = button(t!("Undo"), "action");
        let (content, selection) = (content.clone(), selection.clone());
        undo.connect_clicked(move |button| {
            // It stays there until it worked: a failed one can be tried again.
            let Some((_, moved)) = GONE.with_borrow(Clone::clone) else { return };
            act(button, &content, &selection, move || Done { left: retire::restore(&moved), ..Done::default() });
        });
        foot.append(&undo);
    } else {
        let remove = button(t!("Take out"), "action");
        remove.set_sensitive(marked > 0);
        if marked > 0 {
            remove.set_label(&trf("Take out {count}", &[("count", &marked.to_string())]));
        }
        let (content, selection) = (content.clone(), selection.clone());
        remove.connect_clicked(move |button| {
            let names: Vec<String> = std::mem::take(&mut selection.borrow_mut().usage.marked).into_iter().collect();
            act(button, &content, &selection, move || {
                let refused = Done { refused: true, ..Done::default() };
                let (Some(env), Some(directory)) = (Environment::from_process(None), arsenal::environment::directory()) else { return refused };
                match retire::retire(&env, &directory.join("removed-skills"), &names) {
                    Ok(moved) => Done { taken: Some((names.len(), moved)), ..Done::default() },
                    Err(left) => Done { left, ..refused },
                }
            });
        });
        foot.append(&remove);
    }
    if let Some(failure) = view.usage.failure { foot.append(&label(&tr(failure), "notice")); }
}

/// What taking out or putting back left.
#[derive(Default)]
struct Done {
    taken: Option<(usize, Vec<Moved>)>,
    /// Still away from their place, to try again.
    left: Vec<Moved>,
    refused: bool,
}

/// Does it off the main thread and draws the page again with what it left.
fn act(
    button: &gtk::Button,
    content: &glib::WeakRef<gtk::Box>,
    selection: &Selection,
    work: impl FnOnce() -> Done + Send + 'static,
) {
    button.set_sensitive(false);
    let (content, selection) = (content.clone(), selection.clone());
    glib::spawn_future_local(async move {
        let Ok((done, data)) = gio::spawn_blocking(move || (work(), Data::load())).await else { return };
        {
            selection.borrow_mut().usage.failure = if !done.left.is_empty() { Some(t!("Something could not be put back: its place is taken.")) }
                else { done.refused.then_some(t!("They could not be taken out. Nothing changed.")) };
            // One that was refused and changed nothing keeps the way back of the one before.
            if done.taken.is_some() || !done.refused || !done.left.is_empty() {
                GONE.set(done.taken.or_else(|| (!done.left.is_empty()).then_some((done.left.len(), done.left))));
            }
        }
        let root = content.upgrade().and_then(|content| content.parent()).and_downcast::<gtk::Box>();
        if let Some(root) = root { render_with(&root, data, selection); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_end_level_and_keep_the_order() {
        assert_eq!(level(&[8, 10, 5, 5, 5]), 2);
        assert_eq!(level(&[30, 3, 3]), 1);
        assert_eq!(level(&[3, 3, 30]), 2);
        assert_eq!((level(&[9]), level(&[])), (1, 0), "a single one goes first");
    }

    #[test]
    fn a_skill_is_left_over_only_when_no_agent_used_it_this_month() {
        let skill = |claude, codex| Skill { name: "a".into(), title: String::new(), claude: (claude, true), codex: (codex, true), installed: None };
        assert!(!skill(Some(208), Some(2)).old());
        assert!(!skill(Some(30), None).old());
        assert!(skill(Some(31), None).old());
        assert!(!skill(None, None).old(), "never used is not old: it may be new");
        assert_eq!(skill(Some(5), Some(17)).last(), Some(5));
    }
}
