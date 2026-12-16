//! The fixed group tree: areas hold groups, and their order here is the order on screen.
//! A group's id is what the order file stores; it stays within its 20-character limit.

pub struct Group {
    pub id: &'static str,
    pub en: &'static str,
    pub es: &'static str,
    /// Where the group starts and ends, told to the model that places entries.
    pub hint: &'static str,
}

pub struct Area {
    pub en: &'static str,
    pub es: &'static str,
    pub groups: &'static [Group],
}

/// Where entries with no valid placement go.
pub const UNSORTED: &str = "Unsorted";

macro_rules! area {
    ($en:literal, $es:literal, $(($id:literal, $gen:literal, $ges:literal, $hint:literal)),+ $(,)?) => {
        Area { en: $en, es: $es, groups: &[$(Group { id: $id, en: $gen, es: $ges, hint: $hint }),+] }
    };
}

pub const TREE: [Area; 7] = [
    area!("Product and design", "Producto y diseño",
        ("ideas", "Ideas and requirements", "Ideas y requisitos", "deciding what to build"),
        ("ux", "User experience", "Experiencia de uso", "flows and accessibility"),
        ("motion", "Animation and video", "Animación y video", "motion and video")),
    area!("Programming", "Programación",
        ("frontend", "Frontend", "Frontend", "writing screens, visual design, design systems"),
        ("backend", "Backend and APIs", "Backend y APIs", "services and contracts"),
        ("data", "Data", "Datos", "databases, SQL, migrations"),
        ("mobile", "Mobile", "Móvil", "Android and iOS"),
        ("llm", "AI and LLM", "IA y LLM", "building apps that call models")),
    area!("Quality", "Calidad",
        ("testing", "Testing", "Pruebas", "tests and driving a browser"),
        ("debugging", "Debugging", "Depuración", "finding the cause of a failure"),
        ("review", "Code review", "Revisión de código", "judging code already written"),
        ("security", "Security", "Seguridad", "security audits"),
        ("performance", "Performance", "Rendimiento", "speed and resource use")),
    area!("Delivery", "Entrega",
        ("git", "Git and GitHub", "Git y GitHub", "commits and pull requests"),
        ("deploy", "Deployment", "Despliegue", "CI, servers, cloud")),
    area!("Agents", "Agentes",
        ("project-tools", "Project tools", "Herramientas de proyecto", "helping an agent understand and organize a project"),
        ("skills", "Skills and plugins", "Skills y plugins", "finding, creating and installing skills"),
        ("prompts", "Prompts", "Prompts", "writing instructions for models"),
        ("delegation", "Delegation", "Delegación", "handing work to subagents or another agent"),
        ("automation", "Automation", "Automatización", "loops and scheduled tasks"),
        ("context", "Context and memory", "Contexto y memoria", "saving tokens and keeping memory")),
    area!("Knowledge and content", "Conocimiento y contenido",
        ("research", "Research", "Investigación", "finding things out across sources"),
        ("decisions", "Decisions", "Decisiones", "choosing between options"),
        ("documents", "Documents", "Documentos", "documents, office files, PDF, reference documentation"),
        ("writing", "Writing", "Redacción", "how a text sounds"),
        ("images-slides", "Images and slides", "Imágenes y presentaciones", "pictures and presentations")),
    area!("System", "Sistema",
        ("packages", "Packages and services", "Paquetes y servicios", "maintaining the computer"),
        ("storage", "Disks and backups", "Discos y respaldos", "space and copies"),
        ("network", "Network and sync", "Red y sincronización", "connections between computers"),
        ("desktop", "Desktop", "Escritorio", "desktop environment and apps")),
];

/// The position of a group in the tree, or `None` when the id is not one of its groups.
pub fn rank(id: &str) -> Option<usize> {
    TREE.iter().flat_map(|area| area.groups).position(|group| group.id == id)
}

/// A group's area index and itself.
pub fn find(id: &str) -> Option<(usize, &'static Group)> {
    TREE.iter().enumerate().find_map(|(index, area)| {
        area.groups.iter().find(|group| group.id == id).map(|group| (index, group))
    })
}

/// Where an area goes, by either of its names.
pub fn area_rank(name: &str) -> Option<usize> {
    TREE.iter().position(|area| area.en == name || area.es == name)
}

/// Where a group goes, by either of its names.
pub fn group_rank(name: &str) -> Option<usize> {
    TREE.iter().flat_map(|area| area.groups).position(|group| group.en == name || group.es == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_fit_the_order_file() {
        let ids: Vec<_> = TREE.iter().flat_map(|area| area.groups).map(|group| group.id).collect();
        assert_eq!(ids.len(), 30);
        assert_eq!(ids.iter().collect::<std::collections::BTreeSet<_>>().len(), ids.len());
        assert!(ids.iter().all(|id| id.len() <= 20));
        assert!(rank("frontend") < rank("backend") && rank(UNSORTED).is_none());
    }
}
