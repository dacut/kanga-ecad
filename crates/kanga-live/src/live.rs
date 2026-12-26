use {
    crate::{SheetInfo, View},
    kanga_kicad_common::Uuid,
    kanga_scene::{Scene, SceneChange},
    std::{collections::HashMap, sync::Arc},
};

/// The most steps that a sheet keeps.
const MAX_STEPS: usize = 64;

/// The largest encoded change that a sheet keeps. It is sent to each viewer on its own, while whole
/// scenes can be shared.
const MAX_CHANGE_BYTES: usize = 128 << 10;

/// The largest encoded scene that is compared with the one before it. Both take many times as much
/// memory then.
const MAX_COMPARED_BYTES: usize = 8 << 20;

/// A revision of a live project.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Position {
    /// Which run of numbers the revision is from (see [`LiveProject::new`]).
    pub instance: Uuid,

    /// The number of the revision. It rises by one each time anything in the project changes.
    pub revision: u64,
}

/// A project at one revision, with what changed in those before it.
#[derive(Clone, Debug)]
pub struct LiveProject {
    position: Position,
    name: String,
    problems: Vec<String>,
    error: Option<String>,
    info_revision: u64,
    sheets: Vec<LiveSheet>,

    /// Where each sheet is in [`Self::sheets`], by ID.
    places: HashMap<String, usize>,
}

/// A sheet of a [`LiveProject`].
#[derive(Clone, Debug)]
pub struct LiveSheet {
    info: SheetInfo,
    scene: Arc<[u8]>,
    revision: u64,

    /// What led to `scene`, from first to last. Each is from the revision the one before it is to.
    steps: Vec<Step>,
}

/// A change to a sheet's scene.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    /// The revision in which the sheet changed before this. The change fits the scenes of this and
    /// of all revisions before [`revision`](Self::revision), as they are the same.
    pub from: u64,

    /// The revision that this leads to.
    pub revision: u64,

    /// The encoded [`SceneChange`].
    pub change: Arc<[u8]>,
}

/// What a viewer needs to show the latest revision of a sheet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SheetChanges<'a> {
    /// Nothing: it has not changed.
    None,

    /// These, one after another.
    Steps(&'a [Step]),

    /// The [whole scene](LiveSheet::scene). What the viewer has is too old, from another instance,
    /// or so different that the changes would be larger. Changes of more than 128 KiB and those of
    /// scenes of more than 8 MiB are not kept.
    Reload,
}

impl LiveProject {
    /// The first revision of a project.
    ///
    /// Revisions are only numbered while a server has the project open. `instance` tells these
    /// numbers from those of another time, so it has to be a new one, such as a random UUID, for
    /// each call.
    pub fn new(instance: Uuid, view: View) -> Self {
        let revision = 1;
        let sheets = view.sheets.into_iter();
        let sheets: Vec<_> =
            sheets.map(|(info, scene)| LiveSheet::new(info, scene, revision)).collect();
        Self {
            position: Position { instance, revision },
            name: view.name,
            problems: view.problems,
            error: None,
            info_revision: revision,
            places: places(&sheets),
            sheets,
        }
    }

    /// The next revision, in which the project looks like `view`, or `None` if it already does.
    pub fn updated(&self, view: View) -> Option<Self> {
        let revision = self.position.revision + 1;
        let has_same_info = self.error.is_none()
            && self.name == view.name
            && self.problems == view.problems
            && self.sheets.iter().map(|sheet| &sheet.info).eq(view.sheets.iter().map(|(i, _)| i));

        let sheets = view.sheets.into_iter().map(|(info, scene)| match self.sheet(&info.id) {
            Some(sheet) => sheet.updated(info, scene, revision),
            None => LiveSheet::new(info, scene, revision),
        });
        let sheets: Vec<LiveSheet> = sheets.collect();
        if has_same_info && sheets.iter().all(|sheet| sheet.revision != revision) {
            return None;
        }

        Some(Self {
            position: Position { revision, ..self.position },
            name: view.name,
            problems: view.problems,
            error: None,
            info_revision: if has_same_info { self.info_revision } else { revision },
            places: places(&sheets),
            sheets,
        })
    }

    /// The next revision, in which the project could not be loaded for the reason `error`, or
    /// `None` if that is so already. The sheets stay as they were, so that viewers can still show
    /// them.
    pub fn failed(&self, error: impl Into<String>) -> Option<Self> {
        let error = Some(error.into());
        if self.error == error {
            return None;
        }
        let revision = self.position.revision + 1;
        let position = Position { revision, ..self.position };
        Some(Self { position, error, info_revision: revision, ..self.clone() })
    }

    /// The revision this is.
    pub fn position(&self) -> Position {
        self.position
    }

    /// The project's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What went wrong while the project was loaded, which did not keep the rest from loading.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Why the project could not be loaded again when it last changed, if so. Everything else is
    /// then from before that.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The last revision in which anything but the scenes changed: the name, the problems, the
    /// error, or which sheets there are, their order, and their [`SheetInfo`].
    pub fn info_revision(&self) -> u64 {
        self.info_revision
    }

    /// The sheets, in the order of their pages.
    pub fn sheets(&self) -> &[LiveSheet] {
        &self.sheets
    }

    /// The sheet with an ID.
    pub fn sheet(&self, id: &str) -> Option<&LiveSheet> {
        self.places.get(id).map(|&place| &self.sheets[place])
    }

    /// What a viewer that shows the sheet as it was at `seen` is missing, or `None` if there is no
    /// such sheet (any longer).
    pub fn changes_since(&self, id: &str, seen: Position) -> Option<SheetChanges<'_>> {
        let sheet = self.sheet(id)?;
        // A later revision than this is not one that this project had.
        if seen.instance != self.position.instance || seen.revision > self.position.revision {
            return Some(SheetChanges::Reload);
        }
        Some(sheet.changes_since(seen.revision))
    }
}

fn places(sheets: &[LiveSheet]) -> HashMap<String, usize> {
    sheets.iter().enumerate().map(|(place, sheet)| (sheet.info.id.clone(), place)).collect()
}

/// The encoded change from one encoded scene to another, unless it is better to load that.
fn change_between(old: &[u8], new: &[u8]) -> Option<Arc<[u8]>> {
    if old.len().max(new.len()) > MAX_COMPARED_BYTES {
        return None;
    }
    let change = SceneChange::between(&Scene::decode(old).ok()?, &Scene::decode(new).ok()?)?;
    let change = change.encode();
    (change.len() <= MAX_CHANGE_BYTES).then(|| change.into())
}

impl LiveSheet {
    fn new(info: SheetInfo, scene: Arc<[u8]>, revision: u64) -> Self {
        Self { info, scene, revision, steps: Vec::new() }
    }

    fn updated(&self, info: SheetInfo, scene: Arc<[u8]>, revision: u64) -> Self {
        if scene == self.scene {
            return Self { info, ..self.clone() };
        }

        // Without a change, viewers have to load the scene again. That always works.
        let Some(change) = change_between(&self.scene, &scene) else {
            return Self::new(info, scene, revision);
        };

        let mut steps = self.steps.clone();
        steps.push(Step { from: self.revision, revision, change });

        // Older steps go once there are too many, or once it is less to send the whole scene.
        let mut bytes = 0;
        let useful = steps.iter().rev().take(MAX_STEPS).take_while(|step| {
            bytes += step.change.len();
            bytes <= scene.len()
        });
        let useful = useful.count();
        steps.drain(..steps.len() - useful);
        Self { info, scene, revision, steps }
    }

    /// What is known of the sheet besides its scene.
    pub fn info(&self) -> &SheetInfo {
        &self.info
    }

    /// The encoded [`Scene`].
    pub fn scene(&self) -> &Arc<[u8]> {
        &self.scene
    }

    /// The last revision in which the scene changed.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changes_since(&self, seen: u64) -> SheetChanges<'_> {
        if seen >= self.revision {
            return SheetChanges::None;
        }
        match self.steps.first() {
            Some(first) if first.from <= seen => {
                let done = self.steps.partition_point(|step| step.revision <= seen);
                SheetChanges::Steps(&self.steps[done..])
            }
            _ => SheetChanges::Reload,
        }
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_scene::{Geometry, Item, ItemId, Layer, Point, Shape},
    };

    const INSTANCE: Uuid = Uuid([1; 16]);

    /// A scene with circles of these sizes.
    fn scene(sizes: &[u32]) -> Scene {
        let item = |(index, &radius): (usize, &u32)| {
            let geometry = Geometry::Circle { center: Point::default(), radius };
            let shape = Shape { layer: 0, stroke: None, fill: None, geometry };
            Item {
                id: ItemId([(index % 255) as u8 + 1; 16]),
                shapes: vec![shape],
                ..Item::default()
            }
        };
        Scene {
            units_per_mm: 10,
            layers: vec![Layer::default()],
            images: Vec::new(),
            items: sizes.iter().enumerate().map(item).collect(),
        }
    }

    fn view(sheets: &[(&str, &[u32])]) -> View {
        let sheet = |&(id, sizes): &(&str, &[u32])| {
            let info = SheetInfo {
                id: id.to_owned(),
                name: id.to_owned(),
                page: String::new(),
                file: String::new(),
                parent: None,
                size_mm: None,
            };
            (info, scene(sizes).encode().into())
        };
        View {
            name: "test".to_owned(),
            problems: Vec::new(),
            sheets: sheets.iter().map(sheet).collect(),
        }
    }

    /// The same, with IDs for many items.
    fn large_view(sizes: &[u32]) -> View {
        let mut scene = scene(sizes);
        for (index, item) in scene.items.iter_mut().enumerate() {
            item.id = ItemId((index as u128).to_be_bytes());
        }
        let mut view = view(&[("a", &[])]);
        view.sheets[0].1 = scene.encode().into();
        view
    }

    fn at(revision: u64) -> Position {
        Position { instance: INSTANCE, revision }
    }

    /// The revisions that the steps from `seen` lead to.
    fn steps(project: &LiveProject, id: &str, seen: u64) -> Option<Vec<u64>> {
        match project.changes_since(id, at(seen)).unwrap() {
            SheetChanges::None => Some(Vec::new()),
            SheetChanges::Steps(steps) => Some(steps.iter().map(|step| step.revision).collect()),
            SheetChanges::Reload => None,
        }
    }

    #[test]
    fn revisions() {
        let sizes = [1; 9];
        let mut changed = sizes;
        let first = LiveProject::new(INSTANCE, view(&[("a", &sizes), ("b", &sizes)]));
        assert!(first.updated(view(&[("a", &sizes), ("b", &sizes)])).is_none());

        changed[0] = 2;
        let second = first.updated(view(&[("a", &changed), ("b", &sizes)])).unwrap();
        assert_eq!((second.position(), second.info_revision()), (at(2), 1));
        assert_eq!(second.sheets().iter().map(LiveSheet::revision).collect::<Vec<_>>(), [2, 1]);

        // The other sheet changes, then the first again.
        let third = second.updated(view(&[("a", &changed), ("b", &changed)])).unwrap();
        changed[1] = 2;
        let fourth = third.updated(view(&[("a", &changed), ("b", &[2, 1, 1, 1, 1, 1, 1, 1, 1])]));
        let fourth = fourth.unwrap();
        assert_eq!(steps(&fourth, "a", 1), Some(vec![2, 4]));
        assert_eq!(steps(&fourth, "a", 2), Some(vec![4]));
        assert_eq!(steps(&fourth, "a", 3), Some(vec![4]));
        assert_eq!(steps(&fourth, "a", 4), Some(vec![]));
        assert_eq!(steps(&fourth, "b", 2), Some(vec![3]));
        assert_eq!(steps(&fourth, "b", 3), Some(vec![]));

        // What this project never had.
        assert_eq!(steps(&fourth, "a", 0), None);
        assert_eq!(steps(&fourth, "a", 5), None);
        let other = Position { instance: Uuid([2; 16]), revision: 4 };
        assert_eq!(fourth.changes_since("a", other), Some(SheetChanges::Reload));
        assert_eq!(fourth.changes_since("c", at(4)), None);
        // The earlier ones are as they were.
        assert_eq!((steps(&second, "a", 1), steps(&first, "a", 1)), (Some(vec![2]), Some(vec![])));
    }

    #[test]
    fn sheets_come_and_go() {
        let first = LiveProject::new(INSTANCE, view(&[("a", &[1]), ("b", &[1])]));
        let second = first.updated(view(&[("b", &[1])])).unwrap();
        assert_eq!((second.info_revision(), second.changes_since("a", at(1))), (2, None));
        assert_eq!(steps(&second, "b", 1), Some(vec![]));

        // It is not known what a viewer of the old one has.
        let third = second.updated(view(&[("b", &[1]), ("a", &[1])])).unwrap();
        assert_eq!((third.info_revision(), steps(&third, "a", 1)), (3, None));

        // Only the order.
        let fourth = third.updated(view(&[("a", &[1]), ("b", &[1])])).unwrap();
        assert_eq!((fourth.info_revision(), steps(&fourth, "a", 3)), (4, Some(vec![])));
    }

    #[test]
    fn errors() {
        let first = LiveProject::new(INSTANCE, view(&[("a", &[1])]));
        let failed = first.failed("no").unwrap();
        assert_eq!(
            (failed.error(), failed.position(), failed.info_revision()),
            (Some("no"), at(2), 2)
        );
        assert_eq!((failed.sheets().len(), steps(&failed, "a", 1)), (1, Some(vec![])));
        assert!(failed.failed("no").is_none());
        assert!(failed.failed("still no").is_some());

        // It loads again, and is as it was.
        let third = failed.updated(view(&[("a", &[1])])).unwrap();
        assert_eq!((third.error(), third.position(), third.info_revision()), (None, at(3), 3));

        let mut with_problem = view(&[("a", &[1])]);
        with_problem.problems.push("something".to_owned());
        assert_eq!(third.updated(with_problem).unwrap().info_revision(), 4);
    }

    #[test]
    fn history_is_limited() {
        // Many small changes to a large sheet.
        let mut sizes = [1; 250];
        let mut project = LiveProject::new(INSTANCE, view(&[("a", &sizes)]));
        for index in 0..100 {
            sizes[index] = 2;
            project = project.updated(view(&[("a", &sizes)])).unwrap();
        }
        let oldest = 101 - MAX_STEPS as u64;
        assert_eq!(steps(&project, "a", oldest).map(|steps| steps.len()), Some(MAX_STEPS));
        assert_eq!(steps(&project, "a", oldest - 1), None);

        // One that changes everything.
        let project = project.updated(view(&[("a", &[3; 250])])).unwrap();
        assert_eq!(steps(&project, "a", 101), None);
        assert_eq!(steps(&project, "a", 102), Some(vec![]));
        // Small changes after it work again.
        sizes = [3; 250];
        sizes[7] = 4;
        let project = project.updated(view(&[("a", &sizes)])).unwrap();
        assert_eq!((steps(&project, "a", 101), steps(&project, "a", 102)), (None, Some(vec![103])));
    }

    /// What would take a lot of memory to compare or to send to each viewer is loaded again.
    #[test]
    fn large_changes() {
        // One circle of many, whose shapes take about 20 bytes each.
        let count = MAX_COMPARED_BYTES / scene(&[1; 100]).encode().len() * 100;
        for (count, changed, is_kept) in [
            (count / 2, 10, true),
            (count / 2, MAX_CHANGE_BYTES / 10, false),
            (count * 3 / 2, 10, false),
        ] {
            let mut sizes = vec![1; count];
            let project = LiveProject::new(INSTANCE, large_view(&sizes));
            sizes[..changed].fill(2);
            let project = project.updated(large_view(&sizes)).unwrap();
            assert_eq!(steps(&project, "a", 1).is_some(), is_kept, "{count} {changed}");
            assert_eq!(steps(&project, "a", 2), Some(vec![]));
        }
    }

    /// Viewers that look only now and then always end up with the same scenes.
    #[test]
    fn viewers_catch_up() {
        let mut random = 1_u32;
        let mut next = |limit: usize| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 16) as usize % limit
        };
        let mut sizes = vec![1; 40];
        let mut project = LiveProject::new(INSTANCE, view(&[("a", &sizes)]));
        let mut viewers = vec![(project.position(), scene(&sizes)); 5];
        let (mut stepped, mut reloaded) = (0, 0);

        for _ in 0..2_000 {
            match next(20) {
                0 => sizes = (0..next(60)).map(|_| next(9) as u32).collect(),
                1..5 => sizes.push(next(9) as u32),
                _ if sizes.is_empty() => {}
                5..9 => drop(sizes.remove(next(sizes.len()))),
                _ => {
                    let index = next(sizes.len());
                    sizes[index] = next(9) as u32;
                }
            }
            if let Some(updated) = project.updated(view(&[("a", &sizes)])) {
                project = updated;
            }

            for (index, (seen, shown)) in viewers.iter_mut().enumerate() {
                // Some look much less often.
                if next(1 << (2 * index)) > 0 {
                    continue;
                }
                match project.changes_since("a", *seen).unwrap() {
                    SheetChanges::None => {}
                    SheetChanges::Steps(steps) => {
                        for step in steps {
                            SceneChange::decode(&step.change).unwrap().apply(shown).unwrap();
                        }
                        stepped += 1;
                    }
                    SheetChanges::Reload => {
                        *shown = Scene::decode(project.sheets()[0].scene()).unwrap();
                        reloaded += 1;
                    }
                }
                *seen = project.position();
                assert_eq!(*shown, scene(&sizes));
            }
        }
        assert!(stepped > 100 && reloaded > 100, "{stepped} {reloaded}");
    }
}
