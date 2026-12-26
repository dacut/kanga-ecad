//! What differs between two scenes.

use {
    crate::{Geometry, Image, Item, ItemId, Layer, Scene},
    std::{
        cell::LazyCell,
        collections::{HashMap, VecDeque},
        error::Error,
        fmt::{self, Display, Formatter},
        iter, mem,
    },
};

/// What turns one scene into another, such as the next revision of a drawing that a viewer shows.
///
/// It only fits the scene it was made for. Whoever sends changes has to number the scenes, so that a
/// viewer that misses one can tell.
///
/// ```
/// use kanga_scene::{Item, ItemId, Scene, SceneChange};
///
/// let item = |id| Item { id: ItemId([id; 16]), ..Item::default() };
/// let old = Scene { items: vec![item(1), item(2), item(3)], ..Scene::default() };
/// let new = Scene { items: vec![item(1), item(4), item(3)], ..Scene::default() };
///
/// let change = SceneChange::between(&old, &new).unwrap();
/// assert_eq!((change.items[0].kept, change.items[0].removed), (1, 1));
/// assert_eq!(change.items[0].added, [item(4)]);
///
/// let sent = SceneChange::decode(&change.encode()).unwrap();
/// let mut shown = old;
/// sent.apply(&mut shown).unwrap();
/// assert_eq!(shown, new);
/// assert_eq!(SceneChange::between(&shown, &new), None);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneChange {
    /// The new [`Scene::units_per_mm`].
    pub units_per_mm: u32,

    /// All of the new [`Scene::layers`], whether or not they changed.
    pub layers: Vec<Layer>,

    /// Where each of the new [`Scene::images`] comes from.
    pub images: Vec<ImageSource>,

    /// The changes to [`Scene::items`], from first to last. The items after the last one stay.
    pub items: Vec<ItemsChange>,
}

/// Where an image of a changed scene comes from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImageSource {
    /// It is the one at this index in the old scene.
    Kept(u32),

    /// It is new.
    New(Image),
}

/// A change to a run of items. An item that changes is removed and added again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemsChange {
    /// How many of the old items stay before this, counted from the end of the change before it.
    pub kept: u32,

    /// How many of the old items after those are removed.
    pub removed: u32,

    /// The items that take their place.
    pub added: Vec<Item>,
}

/// A change does not fit the scene it was applied to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChangeMismatch;

impl Display for ChangeMismatch {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("the change is for another scene")
    }
}

impl Error for ChangeMismatch {}

impl SceneChange {
    /// What turns `old` into `new`, or `None` if they are the same.
    pub fn between(old: &Scene, new: &Scene) -> Option<Self> {
        let items = items_between(&old.items, &new.items);
        if items.is_empty()
            && old.images == new.images
            && old.layers == new.layers
            && old.units_per_mm == new.units_per_mm
        {
            return None;
        }

        // Images mostly stay where they are. The others are looked up by what is in them.
        let by_content = LazyCell::new(|| {
            let images = old.images.iter().enumerate();
            images.map(|(index, image)| (image, index)).collect::<HashMap<_, _>>()
        });
        let source = |(index, image): (usize, &Image)| {
            let is_same = old.images.get(index) == Some(image);
            match is_same.then_some(index).or_else(|| by_content.get(image).copied()) {
                Some(index) => ImageSource::Kept(count(index)),
                None => ImageSource::New(image.clone()),
            }
        };
        Some(Self {
            units_per_mm: new.units_per_mm,
            layers: new.layers.clone(),
            images: new.images.iter().enumerate().map(source).collect(),
            items,
        })
    }

    /// Changes `scene`, which has to be the one this was made for. This cannot always tell if it is
    /// not. If it is an error, `scene` stays as it was.
    pub fn apply(self, scene: &mut Scene) -> Result<(), ChangeMismatch> {
        // Check everything first, so that a mismatch changes nothing.
        let mut uses = vec![0; scene.images.len()];
        for source in &self.images {
            if let ImageSource::Kept(index) = source {
                *uses.get_mut(*index as usize).ok_or(ChangeMismatch)? += 1;
            }
        }
        let (layer_count, image_count) = (self.layers.len(), self.images.len());
        let mut rest = scene.items.as_slice();
        let check = |items: &[Item]| {
            let fits = items.iter().all(|item| fits(item, layer_count, image_count));
            fits.then_some(()).ok_or(ChangeMismatch)
        };
        for change in &self.items {
            let kept = rest.split_at_checked(change.kept as usize);
            let (kept, after) = kept.ok_or(ChangeMismatch)?;
            check(kept)?;
            check(&change.added)?;
            rest = after.get(change.removed as usize..).ok_or(ChangeMismatch)?;
        }
        check(rest)?;

        let mut old = mem::take(&mut scene.items).into_iter();
        for change in self.items {
            scene.items.extend(old.by_ref().take(change.kept as usize));
            old.by_ref().take(change.removed as usize).for_each(drop);
            scene.items.extend(change.added);
        }
        scene.items.extend(old);

        // Images can be large, so they are only copied if they are kept more than once.
        let mut old = mem::take(&mut scene.images);
        let images = self.images.into_iter().map(|source| match source {
            ImageSource::Kept(index) => {
                let index = index as usize;
                uses[index] -= 1;
                if uses[index] == 0 { mem::take(&mut old[index]) } else { old[index].clone() }
            }
            ImageSource::New(image) => image,
        });
        scene.images = images.collect();
        (scene.units_per_mm, scene.layers) = (self.units_per_mm, self.layers);
        Ok(())
    }
}

/// Whether a scene with so many layers and images has those that the item is on and shows.
fn fits(item: &Item, layers: usize, images: usize) -> bool {
    item.shapes.iter().all(|shape| {
        let has_image = match shape.geometry {
            Geometry::Image { image, .. } => (image as usize) < images,
            _ => true,
        };
        (shape.layer as usize) < layers && has_image
    })
}

fn count(count: usize) -> u32 {
    u32::try_from(count).expect("scenes have fewer than 2^32 of anything")
}

fn items_between(old: &[Item], new: &[Item]) -> Vec<ItemsChange> {
    // Most changes are to a few items, so what is the same around them is quick to set aside.
    let start = iter::zip(old, new).take_while(|(old, new)| old == new).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = iter::zip(old.iter().rev(), new.iter().rev()).take_while(|(o, n)| o == n).count();
    let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);

    let mut changes = Vec::new();
    let (mut old_at, mut new_at, mut kept) = (0, 0, start);
    // What is after the last item that stays is a change too.
    for (old_next, new_next) in staying(old, new).into_iter().chain([(old.len(), new.len())]) {
        if (old_at, new_at) != (old_next, new_next) {
            changes.push(ItemsChange {
                kept: count(mem::take(&mut kept)),
                removed: count(old_next - old_at),
                added: new[new_at..new_next].to_vec(),
            });
        }
        (old_at, new_at, kept) = (old_next + 1, new_next + 1, kept + 1);
    }
    changes
}

/// The items that are the same in both and in the same order, by their indices in `old` and `new`: as
/// many as there can be if no two items have the same ID.
fn staying(old: &[Item], new: &[Item]) -> Vec<(usize, usize)> {
    let mut by_id: HashMap<ItemId, VecDeque<usize>> = HashMap::new();
    for (index, item) in old.iter().enumerate() {
        by_id.entry(item.id).or_default().push_back(index);
    }

    // The longest series of these in which the old indices rise too. For each length, `ends` has the
    // pair that ends such a series with the lowest old index.
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    for (new_index, item) in new.iter().enumerate() {
        let Some(candidates) = by_id.get_mut(&item.id) else { continue };
        let Some(old_index) = candidates.pop_front() else { continue };
        if old[old_index] != *item {
            continue;
        }

        let length = ends.partition_point(|&end| pairs[end].0 < old_index);
        before.push(length.checked_sub(1).map(|last| ends[last]));
        match ends.get_mut(length) {
            Some(end) => *end = pairs.len(),
            None => ends.push(pairs.len()),
        }
        pairs.push((old_index, new_index));
    }

    let last = ends.last().copied();
    let mut series: Vec<(usize, usize)> =
        iter::successors(last, |&pair| before[pair]).map(|pair| pairs[pair]).collect();
    series.reverse();
    series
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{Point, Shape},
    };

    /// An item whose shape tells its version.
    fn item(id: u8, version: u32) -> Item {
        let geometry = Geometry::Circle { center: Point::default(), radius: version };
        let shape = Shape { layer: 0, stroke: None, fill: None, geometry };
        Item { id: ItemId([id; 16]), shapes: vec![shape], ..Item::default() }
    }

    fn scene(items: &[(u8, u32)]) -> Scene {
        Scene {
            units_per_mm: 10,
            layers: vec![Layer::default()],
            images: Vec::new(),
            items: items.iter().map(|&(id, version)| item(id, version)).collect(),
        }
    }

    /// Gives what is kept, removed, and added in each change, after checking that they work.
    fn changes(old: &[(u8, u32)], new: &[(u8, u32)]) -> Vec<(u32, u32, usize)> {
        let (old, new) = (scene(old), scene(new));
        let Some(change) = SceneChange::between(&old, &new) else {
            assert_eq!(old, new);
            return Vec::new();
        };
        let changes = change.items.iter().map(|c| (c.kept, c.removed, c.added.len())).collect();
        assert_eq!(SceneChange::decode(&change.encode()).as_ref(), Ok(&change));
        let mut changed = old;
        change.apply(&mut changed).unwrap();
        assert_eq!(changed, new);
        changes
    }

    #[test]
    fn items() {
        let all = [(1, 0), (2, 0), (3, 0), (4, 0), (5, 0)];
        assert_eq!(changes(&all, &all), []);
        assert_eq!(changes(&all, &[]), [(0, 5, 0)]);
        assert_eq!(changes(&[], &all), [(0, 0, 5)]);
        assert_eq!(changes(&all, &[&all[..], &[(6, 0)]].concat()), [(5, 0, 1)]);
        // Two that are not next to each other.
        let changed = [(1, 0), (2, 1), (3, 0), (4, 1), (5, 0)];
        assert_eq!(changes(&all, &changed), [(1, 1, 1), (1, 1, 1)]);
        // One that moves to the front, and one that moves back.
        let moved = [(5, 0), (1, 0), (2, 0), (3, 0), (4, 0)];
        assert_eq!(changes(&all, &moved), [(0, 0, 1), (4, 1, 0)]);
        assert_eq!(changes(&moved, &all), [(0, 1, 0), (4, 0, 1)]);
        // Items with the same ID.
        assert_eq!(changes(&[(1, 0), (1, 1), (2, 0)], &[(1, 1), (2, 0)]), [(0, 1, 0)]);
        assert_eq!(changes(&[(1, 0), (2, 0), (1, 0)], &[(1, 0), (1, 0)]), [(1, 1, 0)]);
    }

    /// Every way to make a few items from a few others.
    #[test]
    fn all_small_changes() {
        let lists: Vec<Vec<(u8, u32)>> = (0..4_u32.pow(4))
            .map(|n| {
                let digits = (0..4).map(|place| n / 4_u32.pow(place) % 4);
                digits
                    .filter(|&digit| digit > 0)
                    .map(|digit| (digit as u8 / 2, digit % 2))
                    .collect()
            })
            .collect();
        for old in &lists {
            for new in &lists {
                changes(old, new);
            }
        }
    }

    #[test]
    fn images_and_layers() {
        let image = |byte| Image {
            media_type: "image/png".to_owned(),
            width: 1,
            height: 1,
            data: vec![byte],
        };
        let mut old = scene(&[(1, 0)]);
        old.images = vec![image(1), image(2)];
        let mut new = old.clone();
        new.images = vec![image(2), image(3)];
        new.layers.push(Layer { name: "New".to_owned(), ..Layer::default() });
        new.units_per_mm = 20;

        let change = SceneChange::between(&old, &new).unwrap();
        assert_eq!(change.images, [ImageSource::Kept(1), ImageSource::New(image(3))]);
        assert_eq!((&change.layers, change.items.len()), (&new.layers, 0));
        assert_eq!(SceneChange::decode(&change.encode()).as_ref(), Ok(&change));
        let kept = old.images[1].data.as_ptr();
        change.apply(&mut old).unwrap();
        assert_eq!(old, new);
        assert_eq!(old.images[0].data.as_ptr(), kept, "copied");

        // The same image twice.
        new.images = vec![image(3), image(2), image(3)];
        let change = SceneChange::between(&old, &new).unwrap();
        assert_eq!(change.images, [1, 0, 1].map(ImageSource::Kept));
        change.apply(&mut old).unwrap();
        assert_eq!(old, new);
    }

    #[test]
    fn mismatches_change_nothing() {
        let old = scene(&[(1, 0), (2, 0)]);
        let layers = old.layers.clone();
        let change = |kept, removed| ItemsChange { kept, removed, added: Vec::new() };
        for bad in [
            SceneChange { layers: layers.clone(), items: vec![change(3, 0)], ..Default::default() },
            SceneChange { layers: layers.clone(), items: vec![change(1, 2)], ..Default::default() },
            SceneChange {
                layers: layers.clone(),
                items: vec![change(0, u32::MAX), change(u32::MAX, u32::MAX)],
                ..Default::default()
            },
            SceneChange { layers, images: vec![ImageSource::Kept(0)], ..Default::default() },
            // The items that stay have no layer.
            SceneChange::default(),
        ] {
            let mut scene = old.clone();
            assert_eq!(bad.apply(&mut scene), Err(ChangeMismatch));
            assert_eq!(scene, old);
        }
    }
}
