//! Board files: `(kicad_pcb (version ...) (generator ...) ...)`.

use {
    crate::{
        items::{DrillMap, Generator, GridItem, Target},
        layers::{BoardLayer, decode_layers, encode_layers},
        setup::Setup,
    },
    kanga_kicad_board_item::{
        Barcode, BoardPoint, Constraint, Dimension, Group, NetRef, ReferenceImage, Shape, Table,
        Text, TextBox, Track, Via, ViaPadstack, Zone, maybe_absent_bool,
    },
    kanga_kicad_common::{
        BOARD_VERSION, EmbeddedFiles, InvalidItem, MIN_BOARD_VERSION, Paper, PcbCoord, TitleBlock,
        Uuid,
    },
    kanga_kicad_footprint::{Drawing as FootprintDrawing, Footprint},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_pad::UnusedLayers,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FileFormat, FormatMode, FromSexpr, List,
        ListDecoder, Locator, ParseOptions, ReadError, ToSexpr, Value, from_str, pair, parse_with,
    },
    std::{
        borrow::Cow,
        collections::{BTreeMap, HashMap, HashSet},
    },
};

/// The generator name written for boards created with [`Board::new`].
pub const GENERATOR: &str = "kanga-ecad";

/// The first version whose items all read the same in the current format. Before it, bold text was
/// wider (20260826), footprint items were placed differently (20260616), nets could be numbers
/// (20251028), and more. The readable items of an older board are migrated when they are read, but
/// items kept as written by [`Board::parse_lenient`] are not.
pub const ITEMS_UNCHANGED_SINCE: u32 = 20260826;

/// A graphic item on a board, not in a footprint (one of KiCad's board "drawings").
#[derive(Clone, Debug, PartialEq)]
pub enum BoardDrawing {
    /// A line, rectangle, circle, arc, polygon, curve, or ellipse: `(gr_line ...)` and so on.
    Shape(Shape),

    /// Text: `(gr_text ...)`.
    Text(Text),

    /// A text box: `(gr_text_box ...)`.
    TextBox(TextBox),

    /// A table: `(table ...)`.
    Table(Table),

    /// A dimension: `(dimension ...)`.
    Dimension(Dimension),

    /// A reference image: `(image ...)`.
    Image(ReferenceImage),

    /// A barcode: `(barcode ...)`.
    Barcode(Barcode),

    /// A layer alignment target: `(target ...)`.
    Target(Target),

    /// A local grid: `(grid_item ...)`.
    GridItem(GridItem),

    /// A drill map: `(drill_map ...)`.
    DrillMap(DrillMap),

    /// A table KiCad generates from the board: `(drill_chart ...)` or `(stackup_table ...)`.
    /// These are not yet modeled, and are kept as written.
    GeneratedTable(Value),
}

impl BoardDrawing {
    /// The item's UUID, if it has one.
    pub fn uuid(&self) -> Option<Uuid> {
        match self {
            Self::Shape(item) => item.uuid,
            Self::Text(item) => item.uuid,
            Self::TextBox(item) => item.uuid,
            Self::Table(item) => item.uuid,
            Self::Dimension(item) => item.uuid,
            Self::Image(item) => item.uuid,
            Self::Barcode(item) => item.uuid,
            Self::Target(item) => item.uuid,
            Self::GridItem(item) => item.uuid,
            Self::DrillMap(item) => item.uuid,
            Self::GeneratedTable(value) => value
                .as_list()
                .and_then(|list| list.child("uuid"))
                .and_then(|uuid| uuid.args().first())
                .and_then(Value::as_atom)
                .and_then(|atom| atom.text().parse().ok()),
        }
    }

    /// Reads the drawing with head `head`, or returns `None` for other heads.
    fn decode(head: &str, value: &Value, ctx: &Context) -> Option<Result<Self, DecodeError>> {
        let drawing = match head {
            "gr_text" => Text::from_sexpr(value, ctx).map(Self::Text),
            "gr_text_box" => TextBox::from_sexpr(value, ctx).map(Self::TextBox),
            "table" => Table::from_sexpr(value, ctx).map(Self::Table),
            "dimension" => Dimension::from_sexpr(value, ctx).map(Self::Dimension),
            "image" => ReferenceImage::from_sexpr(value, ctx).map(Self::Image),
            "barcode" => Barcode::from_sexpr(value, ctx).map(Self::Barcode),
            "target" => Target::from_sexpr(value, ctx).map(Self::Target),
            "grid_item" => GridItem::from_sexpr(value, ctx).map(Self::GridItem),
            "drill_map" => DrillMap::from_sexpr(value, ctx).map(Self::DrillMap),
            "drill_chart" | "stackup_table" => Ok(Self::GeneratedTable(value.clone())),
            head if head.starts_with("gr_") && Shape::is_shape_head(head) => {
                Shape::from_sexpr(value, ctx).map(Self::Shape)
            }
            _ => return None,
        };

        Some(drawing)
    }
}

/// Writes the item as it is written on a board.
impl ToSexpr for BoardDrawing {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let ctx = &ctx.with_format(FileFormat::Board);

        match self {
            Self::Shape(item) => item.to_sexpr(ctx),
            Self::Text(item) => item.to_sexpr(ctx),
            Self::TextBox(item) => item.to_sexpr(ctx),
            Self::Table(item) => item.to_sexpr(ctx),
            Self::Dimension(item) => item.to_sexpr(ctx),
            Self::Image(item) => item.to_sexpr(ctx),
            Self::Barcode(item) => item.to_sexpr(ctx),
            Self::Target(item) => item.to_sexpr(ctx),
            Self::GridItem(item) => item.to_sexpr(ctx),
            Self::DrillMap(item) => item.to_sexpr(ctx),
            Self::GeneratedTable(value) => Ok(value.clone()),
        }
    }
}

/// A track or via.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackItem {
    /// A segment or arc: `(segment ...)` or `(arc ...)`.
    Track(Track),

    /// A via: `(via ...)`.
    Via(Via),
}

impl TrackItem {
    /// The item's UUID, if it has one.
    pub fn uuid(&self) -> Option<Uuid> {
        match self {
            Self::Track(track) => track.uuid,
            Self::Via(via) => via.uuid,
        }
    }

    /// The item's net.
    fn net_mut(&mut self) -> &mut Option<NetRef> {
        match self {
            Self::Track(track) => &mut track.net,
            Self::Via(via) => &mut via.net,
        }
    }
}

impl ToSexpr for TrackItem {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        match self {
            Self::Track(track) => track.to_sexpr(ctx),
            Self::Via(via) => via.to_sexpr(ctx),
        }
    }
}

/// A design variant of the board: `(variant (name "...") (description "..."))`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct BoardVariant {
    /// The variant's name. KiCad matches variant names without regard to case.
    pub name: String,

    /// A description, written when not empty.
    pub description: String,
}

/// Nets that are routed as one, as for length tuning: `(net_chain (name "...") (members (net
/// "...") ...) (terminal_pad "..."))`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct NetChain {
    /// The chain's name.
    pub name: String,

    /// The nets in the chain, by name. KiCad drops nets the board does not have.
    pub members: Vec<String>,

    /// The UUIDs of the pads at the ends of the chain, up to two. KiCad drops pads the board
    /// does not have.
    pub terminal_pads: Vec<Uuid>,
}

/// A board file (`.kicad_pcb`): its layers, settings, footprints, and the items on it.
///
/// Reading follows KiCad's board parser (`PCB_IO_KICAD_SEXPR_PARSER::parseBOARD`) and writing its
/// writer (`PCB_IO_KICAD_SEXPR::format`), back to KiCad 7 ([`MIN_BOARD_VERSION`]). What is read
/// is normalized to what KiCad writes, so that reading what is written gives the same board:
///
/// - Nets given by number, in files before version `20251028`, are named from the board's net
///   list, which is not kept; KiCad writes nets by name.
/// - Tracks not on a copper layer, and zones with no outline, are dropped, as KiCad drops them.
/// - Zones, in footprints too, are limited to the board's layers, with their fills on other
///   layers dropped, and their net if that leaves them off copper.
/// - Group and generator members the board does not have are dropped, and then groups left
///   empty, and tuning patterns and via stacks left empty. A generator whose member tracks and
///   vias are all on one layer is on that layer, unless it is a via stack.
/// - Vias, in generator templates too, and pads connect to zones only on the board's copper
///   layers, and pads that remove unused layers always list them; a custom via padstack has a
///   size for each of the board's copper layers after the front, the front's where none is given.
/// - Constraints without members are dropped.
/// - The footprints' embedded files, with their data, are listed with the board's, as KiCad writes
///   them there: the board's file is kept where both have a name. Footprints on a board list their
///   files without data, so the board's carry it; a footprint added with data of its own, as from
///   a library, has it written with the board's files.
/// - Settings KiCad keeps in the project file, and the legacy net classes, are read and dropped.
///
/// Items are kept in the order they are read, by kind; KiCad sorts each kind when writing, so
/// files KiCad saved are already in its order.
///
/// # Differences from KiCad
///
/// - Generators' properties are kept as written; KiCad reads them into the generator and writes
///   back the generator's settings (see [`Generator`]).
/// - Drill charts and stackup tables are kept as written.
/// - KiCad asks the user what to do with items on unknown layers (names that are not KiCad's
///   layer names); here they are an error, as when KiCad has no user to ask. Items on KiCad's
///   layers that the board does not have are kept, as in KiCad.
#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// The format version read from the file. Boards are always written in the current version,
    /// [`BOARD_VERSION`].
    pub version: u32,

    /// The program that wrote the file.
    pub generator: String,

    /// The version of that program, if recorded.
    pub generator_version: Option<String>,

    /// The board's thickness. `(general (thickness 1.6))`.
    pub thickness: PcbCoord,

    /// Whether teardrops are the legacy kind. `(general (legacy_teardrops no))`.
    pub legacy_teardrops: bool,

    /// The page size.
    pub paper: Paper,

    /// The title block, written when not empty.
    pub title_block: TitleBlock,

    /// The board's layers, in the order KiCad writes them.
    pub layers: Vec<BoardLayer>,

    /// The board's settings.
    pub setup: Setup,

    /// The board's text variables, by name. `(property "name" "value")`.
    pub properties: BTreeMap<String, String>,

    /// The board's design variants. `(variants (variant ...))`, written when there are any.
    pub variants: Vec<BoardVariant>,

    /// The footprints.
    pub footprints: Vec<Footprint>,

    /// The graphic items not in footprints.
    pub drawings: Vec<BoardDrawing>,

    /// The points: `(point ...)`.
    pub points: Vec<BoardPoint>,

    /// The tracks and vias.
    pub tracks: Vec<TrackItem>,

    /// The zones not in footprints.
    pub zones: Vec<Zone>,

    /// The groups not in footprints.
    pub groups: Vec<Group>,

    /// The generators: `(generated ...)`.
    pub generators: Vec<Generator>,

    /// The geometric constraints not in footprints.
    pub constraints: Vec<Constraint>,

    /// The items not in footprints that [`parse_lenient`](Self::parse_lenient) could not read,
    /// kept as written, and written back after the other items. Always empty after
    /// [`parse`](Self::parse). A footprint with anything in it that cannot be read is kept whole.
    pub invalid_items: Vec<InvalidItem>,

    /// The net chains. `(net_chains ...)`, written when there are any.
    pub net_chains: Vec<NetChain>,

    /// Whether fonts are embedded. `(embedded_fonts no)`.
    pub embedded_fonts: bool,

    /// The embedded files, with their data, including those of footprints: `(embedded_files
    /// ...)`, written when there are any. When written, the footprints' files of other names are
    /// added.
    pub embedded_files: EmbeddedFiles,
}

impl Default for Board {
    fn default() -> Self {
        Self::new()
    }
}

impl Board {
    /// An empty two-layer board, written by this crate.
    pub fn new() -> Self {
        let mut layers = vec![
            BoardLayer::new(Layer::F_CU, crate::LayerType::Signal),
            BoardLayer::new(Layer::B_CU, crate::LayerType::Signal),
        ];

        for layer in [
            Layer::F_ADHES,
            Layer::B_ADHES,
            Layer::F_PASTE,
            Layer::B_PASTE,
            Layer::F_SILKS,
            Layer::B_SILKS,
            Layer::F_MASK,
            Layer::B_MASK,
            Layer::DWGS_USER,
            Layer::CMTS_USER,
            Layer::ECO1_USER,
            Layer::ECO2_USER,
            Layer::EDGE_CUTS,
            Layer::MARGIN,
            Layer::F_CRTYD,
            Layer::B_CRTYD,
            Layer::F_FAB,
            Layer::B_FAB,
        ] {
            layers.push(BoardLayer::new(layer, crate::LayerType::User));
        }

        Self {
            version: BOARD_VERSION,
            generator: GENERATOR.to_owned(),
            generator_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            thickness: PcbCoord::from_mm(1.6),
            legacy_teardrops: false,
            paper: Paper::default(),
            title_block: TitleBlock::default(),
            layers,
            setup: Setup::default(),
            properties: BTreeMap::new(),
            variants: Vec::new(),
            footprints: Vec::new(),
            drawings: Vec::new(),
            points: Vec::new(),
            tracks: Vec::new(),
            zones: Vec::new(),
            groups: Vec::new(),
            generators: Vec::new(),
            constraints: Vec::new(),
            invalid_items: Vec::new(),
            net_chains: Vec::new(),
            embedded_fonts: false,
            embedded_files: EmbeddedFiles::default(),
        }
    }

    /// Parses the text of a `.kicad_pcb` file. Fails if anything cannot be read; see
    /// [`parse_lenient`](Self::parse_lenient) to keep the rest.
    pub fn parse(source: &str) -> Result<Self, ReadError> {
        from_str(source, &ParseOptions::new(), &Context::default())
    }

    /// Parses the text of a `.kicad_pcb` file, setting aside items that cannot be read.
    ///
    /// Those are kept in [`invalid_items`](Self::invalid_items), with the reason and location, and
    /// are written back unchanged. Groups keep them as members, and net chains keep all their nets
    /// and pads, as the unreadable items may be what has them. Invalid syntax, an unsupported
    /// version, and problems in what is not an item (the layers and the setup, for example) are
    /// still errors.
    ///
    /// Anything [`parse`](Self::parse) reads, this reads the same. That includes a footprint whose
    /// list of embedded files cannot be read: as in KiCad, it is read without them.
    pub fn parse_lenient(source: &str) -> Result<Self, ReadError> {
        let value = parse_with(source, &ParseOptions::new()).map_err(ReadError::Parse)?;

        let mut board = Self::decode(&value, true).map_err(|error| {
            let location = error.span().map(|span| span.location(source));
            ReadError::Decode { error, location }
        })?;

        let mut locator = Locator::new(source);
        board.invalid_items.iter_mut().for_each(|item| item.locate(&mut locator));
        Ok(board)
    }

    /// Whether the board can be written: it cannot if it is older than [`ITEMS_UNCHANGED_SINCE`]
    /// and still has items that could not be read (by [`parse_lenient`](Self::parse_lenient)).
    /// Those are kept as written, without the migrations the rest gets, so in a current-format
    /// file they could read differently. Remove or repair them to save.
    pub fn check_writable(&self) -> Result<(), EncodeError> {
        if !self.invalid_items.is_empty() && self.version < ITEMS_UNCHANGED_SINCE {
            return Err(EncodeError::Invalid(format!(
                "{} unreadable items of a version {} board are kept as written, and could read \
                 differently in the current format; remove or repair them to save",
                self.invalid_items.len(),
                self.version
            )));
        }

        Ok(())
    }

    /// Writes the board as KiCad formats it.
    pub fn to_kicad_string(&self) -> Result<String, EncodeError> {
        let ctx = Context::for_format(FileFormat::Board, BOARD_VERSION);
        Ok(self.to_sexpr(&ctx)?.to_kicad_string(FormatMode::Normal))
    }

    /// The layers the board has.
    pub fn enabled_layers(&self) -> LayerSet {
        self.layers.iter().map(|layer| layer.layer).collect()
    }

    /// The number of copper layers.
    pub fn copper_layer_count(&self) -> usize {
        self.layers.iter().filter(|layer| layer.layer.is_copper()).count()
    }

    /// The names of the nets the board's items use.
    pub fn net_names(&self) -> HashSet<String> {
        let mut names = HashSet::new();
        let mut add = |net: &Option<NetRef>| {
            if let Some(NetRef::Name(name)) = net {
                names.insert(name.clone());
            }
        };

        for track in &self.tracks {
            match track {
                TrackItem::Track(track) => add(&track.net),
                TrackItem::Via(via) => add(&via.net),
            }
        }

        self.zones.iter().for_each(|zone| add(&zone.net));

        for drawing in &self.drawings {
            if let BoardDrawing::Shape(shape) = drawing {
                add(&shape.net);
            }
        }

        for footprint in &self.footprints {
            footprint.pads.iter().for_each(|pad| add(&pad.net));
            footprint.zones.iter().for_each(|zone| add(&zone.net));

            for drawing in &footprint.drawings {
                if let FootprintDrawing::Shape(shape) = drawing {
                    add(&shape.net);
                }
            }
        }

        names
    }

    /// Calls `f` on every net of the board's items, including those in footprints and generator
    /// templates.
    fn for_each_net(&mut self, mut f: impl FnMut(&mut Option<NetRef>)) {
        self.tracks.iter_mut().for_each(|track| f(track.net_mut()));
        self.zones.iter_mut().for_each(|zone| f(&mut zone.net));

        for drawing in &mut self.drawings {
            if let BoardDrawing::Shape(shape) = drawing {
                f(&mut shape.net);
            }
        }

        for footprint in &mut self.footprints {
            footprint.pads.iter_mut().for_each(|pad| f(&mut pad.net));
            footprint.zones.iter_mut().for_each(|zone| f(&mut zone.net));

            for drawing in &mut footprint.drawings {
                if let FootprintDrawing::Shape(shape) = drawing {
                    f(&mut shape.net);
                }
            }
        }

        for generator in &mut self.generators {
            generator.templates.iter_mut().for_each(|(_, via)| f(&mut via.net));
        }
    }

    /// The UUIDs of the items directly on the board, which its groups may hold.
    fn item_uuids(&self) -> HashSet<Uuid> {
        let footprints = self.footprints.iter().map(|footprint| footprint.uuid);
        let drawings = self.drawings.iter().map(BoardDrawing::uuid);
        let points = self.points.iter().map(|point| point.uuid);
        let tracks = self.tracks.iter().map(TrackItem::uuid);
        let zones = self.zones.iter().map(|zone| zone.uuid);
        let groups = self.groups.iter().map(|group| group.uuid);
        let generators = self.generators.iter().map(|generator| Some(generator.uuid));
        let constraints = self.constraints.iter().map(|constraint| constraint.uuid);
        let invalid = self.invalid_items.iter().map(InvalidItem::uuid);

        footprints
            .chain(drawings)
            .chain(points)
            .chain(tracks)
            .chain(zones)
            .chain(groups)
            .chain(generators)
            .chain(constraints)
            .chain(invalid)
            .flatten()
            .collect()
    }

    /// Makes what was read what KiCad writes, as described on [`Board`].
    fn finish_decoding(&mut self, legacy_nets: &HashMap<i64, String>) {
        self.for_each_net(|net| {
            if let Some(NetRef::Number(number)) = net {
                *net = legacy_nets
                    .get(&i64::from(*number))
                    .filter(|name| !name.is_empty())
                    .map(|name| NetRef::Name(name.clone()));
            }
        });

        self.tracks.retain(|track| match track {
            TrackItem::Track(track) => track.layer.is_copper(),
            TrackItem::Via(_) => true,
        });

        let enabled = self.enabled_layers();

        self.zones.retain(|zone| zone.outline.iter().any(|polygon| !polygon.is_empty()));

        // KiCad writes zones, in footprints too, on the board's layers only. With none left, it
        // keeps the zone's own.
        let footprint_zones = self.footprints.iter_mut().flat_map(|footprint| &mut footprint.zones);

        for zone in self.zones.iter_mut().chain(footprint_zones) {
            let layers = zone.layers & enabled;

            if !layers.is_empty() {
                zone.layers = layers;
            }

            zone.filled_polygons.retain(|polygon| zone.layers.contains(polygon.layer));

            // A zone left off copper has no net, as KiCad writes none for it.
            if !zone.is_on_copper() {
                zone.net = None;
            }
        }

        self.normalize_copper_layers(enabled & LayerSet::ALL_COPPER);

        self.constraints.retain(|constraint| !constraint.members.is_empty());
        self.resolve_groups();
        self.set_generator_layers();

        // Items that could not be read may have the nets and pads that seem to be missing.
        if self.invalid_items.is_empty() {
            self.prune_net_chains();
        }
    }

    /// Drops net chain members and terminal pads the board does not have, and then the chains
    /// KiCad does not write.
    fn prune_net_chains(&mut self) {
        let nets = self.net_names();
        let pads: HashSet<Uuid> = self
            .footprints
            .iter()
            .flat_map(|footprint| footprint.pads.iter().filter_map(|pad| pad.uuid))
            .collect();

        for chain in &mut self.net_chains {
            chain.members.retain(|net| nets.contains(net));
            chain.terminal_pads.retain(|pad| pads.contains(pad));
        }

        self.net_chains.retain(|chain| {
            !chain.members.is_empty()
                && (chain.members.len() > 1
                    || !chain.terminal_pads.is_empty()
                    || !chain.name.is_empty())
        });
    }

    /// Limits what vias and pads have for each copper layer to the board's `copper` layers, as
    /// KiCad writes them: zone connections only on those layers (and always for pads that remove
    /// unused layers), and a custom via padstack's size for each of them after the front, the
    /// front's size where none is given.
    fn normalize_copper_layers(&mut self, copper: LayerSet) {
        let via = |via: &mut Via| {
            via.zone_layer_connections &= copper;

            if let ViaPadstack::Custom(sizes) = &mut via.padstack {
                *sizes = copper
                    .iter()
                    .filter(|&layer| layer != Layer::F_CU)
                    .map(|layer| (layer, sizes.get(&layer).copied().unwrap_or(via.size)))
                    .collect();
            }
        };

        for track in &mut self.tracks {
            if let TrackItem::Via(v) = track {
                via(v);
            }
        }

        for generator in &mut self.generators {
            generator.templates.iter_mut().for_each(|(_, v)| via(v));
        }

        for pad in self.footprints.iter_mut().flat_map(|footprint| &mut footprint.pads) {
            if pad.unused_layers != UnusedLayers::KeepAll {
                pad.zone_layer_connections =
                    Some(pad.zone_layer_connections.unwrap_or(LayerSet::EMPTY) & copper);
            }
        }
    }

    /// Drops group and generator members the board does not have, and then the groups and
    /// generators KiCad does not write, until none are dropped.
    fn resolve_groups(&mut self) {
        loop {
            let items = self.item_uuids();

            for group in &mut self.groups {
                group.members.retain(|member| items.contains(member));
                group.members.sort_by_cached_key(Uuid::to_string);
                group.members.dedup();
            }

            for generator in &mut self.generators {
                generator.members.retain(|member| items.contains(member));
                generator.members.dedup();
            }

            let count = self.groups.len() + self.generators.len();
            self.groups.retain(|group| !group.members.is_empty());
            self.generators.retain(|generator| !generator.is_ghost());

            if self.groups.len() + self.generators.len() == count {
                break;
            }
        }
    }

    /// Puts each generator but via stacks on the layer of its member tracks and vias, when they
    /// are all on one, as KiCad does when reading it. One with a member that could not be read
    /// keeps its own layer, as the member may be on another.
    fn set_generator_layers(&mut self) {
        let invalid: HashSet<Uuid> =
            self.invalid_items.iter().filter_map(InvalidItem::uuid).collect();
        let layers: HashMap<Uuid, Layer> = self
            .tracks
            .iter()
            .filter_map(|track| match track {
                TrackItem::Track(track) => Some((track.uuid?, track.layer)),
                TrackItem::Via(via) => Some((via.uuid?, via.top)),
            })
            .collect();

        for generator in &mut self.generators {
            if generator.generator_type == "via_stack"
                || generator.members.iter().any(|member| invalid.contains(member))
            {
                continue;
            }

            let mut member_layers = generator.members.iter().filter_map(|uuid| layers.get(uuid));

            if let Some(&first) = member_layers.next()
                && member_layers.all(|&layer| layer == first)
            {
                generator.layer = first;
            }
        }
    }
}

/// Reads `(net_chain ...)` as KiCad's `parseNET_CHAINS_SECTION` does: members are `(net "name")`,
/// or in older files `(net 3)` or `(member (net 3))`, and a chain has up to two terminal pads.
/// Unknown entries are skipped.
fn decode_net_chain(
    mut d: ListDecoder<'_>,
    legacy_nets: &HashMap<i64, String>,
    ctx: &Context,
) -> Result<NetChain, DecodeError> {
    let mut chain = NetChain::default();

    for child in d.children() {
        let mut child = child?;

        match child.head() {
            "name" => chain.name = child.single(ctx)?,
            "members" => {
                for member in child.children() {
                    let mut member = member?;

                    let net = match member.head() {
                        "net" => member,
                        "member" => match member.children().next() {
                            Some(net) => net?,
                            None => continue,
                        },
                        _ => continue,
                    };

                    if net.head() != "net" {
                        continue;
                    }

                    let name = match NetRef::decode(net, ctx)? {
                        Some(NetRef::Name(name)) => Some(name),
                        Some(NetRef::Number(number)) => {
                            legacy_nets.get(&i64::from(number)).cloned()
                        }
                        None => None,
                    };

                    if let Some(name) = name.filter(|name| !name.is_empty()) {
                        chain.members.push(name);
                    }
                }
            }
            "terminal_pad" if chain.terminal_pads.len() < 2 => {
                let text: String = child.single(ctx)?;

                if let Ok(uuid) = text.parse() {
                    chain.terminal_pads.push(uuid);
                }
            }
            _ => {}
        }
    }

    Ok(chain)
}

/// Reads `(variants (variant (name "...") (description "...")) ...)` as KiCad's `parseVariants`
/// does: a name repeated in another case, the base design's name, and an empty name are ignored.
fn decode_variants(
    mut d: ListDecoder<'_>,
    variants: &mut Vec<BoardVariant>,
    ctx: &Context,
) -> Result<(), DecodeError> {
    for child in d.children() {
        let mut child = child?;

        if child.head() != "variant" {
            return Err(child.unexpected());
        }

        let mut variant = BoardVariant::default();

        for item in child.children() {
            let item = item?;

            match item.head() {
                "name" => variant.name = item.single(ctx)?,
                "description" => variant.description = item.single(ctx)?,
                _ => return Err(item.unexpected()),
            }
        }

        let same = |name: &str| name.to_lowercase() == variant.name.to_lowercase();

        if variant.name.is_empty() || same("< Default >") {
            continue;
        }

        match variants.iter_mut().find(|existing| same(&existing.name)) {
            Some(existing) if !variant.description.is_empty() => {
                existing.description = variant.description;
            }
            Some(_) => {}
            None => variants.push(variant),
        }
    }

    Ok(())
}

/// The version of a board, from its `(version ...)`.
fn decode_version(d: &ListDecoder<'_>, value: &Value, ctx: &Context) -> Result<u32, DecodeError> {
    let Some(version_value) = d.list().child("version") else {
        return Err(DecodeError::invalid(
            format!(
                "the board has no version; boards before version {MIN_BOARD_VERSION} (KiCad 7) \
                 are not supported"
            ),
            value,
        ));
    };

    let version_value = Value::List(version_value.clone());
    let version: u32 = ListDecoder::new(&version_value, "version")?.single(ctx)?;

    if version < MIN_BOARD_VERSION {
        return Err(DecodeError::invalid(
            format!(
                "board version {version} is older than the oldest supported version \
                 {MIN_BOARD_VERSION} (KiCad 7)"
            ),
            &version_value,
        ));
    }

    if version > BOARD_VERSION {
        return Err(DecodeError::unsupported_version(version, BOARD_VERSION, &version_value));
    }

    Ok(version)
}

/// Reads `(kicad_pcb ...)` as KiCad's `parseBOARD` does, normalized as described on [`Board`].
/// Boards older than [`MIN_BOARD_VERSION`] (KiCad 7), newer than [`BOARD_VERSION`], or without a
/// version cannot be read.
impl FromSexpr for Board {
    fn from_sexpr(value: &Value, _ctx: &Context) -> Result<Self, DecodeError> {
        Self::decode(value, false)
    }
}

impl Board {
    /// Reads `(kicad_pcb ...)`. When `lenient`, items that fail to decode are kept as written
    /// instead of failing.
    fn decode(value: &Value, lenient: bool) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "kicad_pcb")?;
        let version = decode_version(&d, value, &Context::default())?;
        let ctx = &Context::for_format(FileFormat::Board, version);

        let mut board = Board { version, ..Board::new() };
        board.generator.clear();
        board.generator_version = None;
        board.layers.clear();

        let mut legacy_nets = HashMap::new();
        let mut footprint_files = Vec::new();
        let mut net_chains = Vec::new();

        for entry in d.entries() {
            let Entry::List(mut child) = entry? else {
                return Err(DecodeError::expected("a list", value));
            };

            match board.decode_item(&child, &mut footprint_files, ctx) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) if lenient => {
                    board.invalid_items.push(InvalidItem::new(child.value(), error));
                    continue;
                }
                Err(error) => return Err(error),
            }

            match child.head() {
                "version" => {}
                "generator" => board.generator = child.single(ctx)?,
                "generator_version" => board.generator_version = Some(child.single(ctx)?),
                // The legacy generator, with its version.
                "host" => board.generator = child.next(ctx)?,
                "general" => {
                    for item in child.children() {
                        let mut item = item?;

                        match item.head() {
                            "thickness" => board.thickness = item.single(ctx)?,
                            "legacy_teardrops" => {
                                board.legacy_teardrops =
                                    maybe_absent_bool(Entry::List(item), true, ctx)?;
                            }
                            // Others are no longer kept.
                            _ => {
                                while let Some(value) = item.next_value() {
                                    if value.as_list().is_some() {
                                        return Err(DecodeError::expected(
                                            "a symbol or number",
                                            value,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                "paper" => board.paper = Paper::from_sexpr(child.value(), ctx)?,
                "title_block" => board.title_block = TitleBlock::from_sexpr(child.value(), ctx)?,
                "layers" => board.layers = decode_layers(child, ctx)?,
                "setup" => board.setup = Setup::decode(child, ctx)?,
                "property" => {
                    let name: String = child.next(ctx)?;
                    let value: String = child.next(ctx)?;
                    child.finish()?;
                    board.properties.entry(name).or_insert(value);
                }
                "variants" => decode_variants(child, &mut board.variants, ctx)?,
                "net" => {
                    let number: i64 = child.next(ctx)?;
                    let name: String = child.next(ctx)?;
                    child.finish()?;

                    if number > 0 {
                        legacy_nets.insert(number, name);
                    }
                }
                "net_chains" => {
                    for chain in child.children() {
                        let chain = chain?;

                        if chain.head() == "net_chain" {
                            net_chains.push(chain.value());
                        }
                    }
                }
                // Legacy net classes are now in the project.
                "net_class" => {}
                "embedded_fonts" => board.embedded_fonts = child.single(ctx)?,
                "embedded_files" => {
                    board.embedded_files = EmbeddedFiles::from_sexpr(child.value(), ctx)?;
                }
                _ if lenient => {
                    board.invalid_items.push(InvalidItem::new(child.value(), child.unexpected()));
                }
                _ => return Err(child.unexpected()),
            }
        }

        for chain in net_chains {
            board.net_chains.push(decode_net_chain(ListDecoder::any(chain)?, &legacy_nets, ctx)?);
        }

        if board.layers.is_empty() {
            board.layers = Board::new().layers;
        }

        // KiCad writes the footprints' files with the board's, the board's first; a footprint's
        // keeps its own data unless the board has a file of that name.
        for files in &footprint_files {
            board.embedded_files.merge(files);
        }

        board.finish_decoding(&legacy_nets);
        Ok(board)
    }

    /// Adds `item` to the board, returning whether it is one of the kinds of items boards have.
    /// Adds nothing if it cannot be read. The embedded files of a footprint are added to
    /// `footprint_files`.
    fn decode_item(
        &mut self,
        item: &ListDecoder<'_>,
        footprint_files: &mut Vec<EmbeddedFiles>,
        ctx: &Context,
    ) -> Result<bool, DecodeError> {
        let value = item.value();

        if let Some(drawing) = BoardDrawing::decode(item.head(), value, ctx) {
            self.drawings.push(drawing?);
            return Ok(true);
        }

        match item.head() {
            "footprint" | "module" => {
                self.footprints.push(Footprint::from_sexpr(value, ctx)?);

                // A footprint's files lose their data when it is read for a board; the data
                // goes with the board's files. The footprint skips files it cannot read, as
                // KiCad does, and so does this.
                if let Some(files) = item.list().child("embedded_files")
                    && let Ok(files) = EmbeddedFiles::from_sexpr(&Value::List(files.clone()), ctx)
                {
                    footprint_files.push(files);
                }
            }
            "segment" | "arc" => {
                self.tracks.push(TrackItem::Track(Track::from_sexpr(value, ctx)?));
            }
            "via" => self.tracks.push(TrackItem::Via(Via::from_sexpr(value, ctx)?)),
            "zone" => self.zones.push(Zone::from_sexpr(value, ctx)?),
            "point" => self.points.push(BoardPoint::from_sexpr(value, ctx)?),
            "group" => self.groups.push(Group::from_sexpr(value, ctx)?),
            "generated" => self.generators.push(Generator::from_sexpr(value, ctx)?),
            "constraint" => self.constraints.push(Constraint::from_sexpr(value, ctx)?),
            _ => return Ok(false),
        }

        Ok(true)
    }
}

/// Writes `(kicad_pcb ...)` in the current format version, as KiCad's `format( BOARD* )` does.
/// Fails if [`Board::check_writable`] does.
impl ToSexpr for Board {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        self.check_writable()?;

        let ctx = &ctx.with_format(FileFormat::Board).with_version(BOARD_VERSION);
        let mut list = List::named("kicad_pcb")?
            .with(pair("version", &BOARD_VERSION, ctx)?)
            .with(pair("generator", &self.generator, ctx)?);

        if let Some(version) = &self.generator_version {
            list.push(pair("generator_version", version, ctx)?);
        }

        list.push(
            List::named("general")?.with(pair("thickness", &self.thickness, ctx)?).with(pair(
                "legacy_teardrops",
                &self.legacy_teardrops,
                ctx,
            )?),
        );
        list.push(self.paper.to_sexpr(ctx)?);

        if !self.title_block.is_empty() {
            list.push(self.title_block.to_sexpr(ctx)?);
        }

        list.push(encode_layers(&self.layers)?);
        list.push(self.setup.to_sexpr(ctx)?);

        for (name, value) in &self.properties {
            list.push(
                List::named("property")?
                    .with(Atom::string(name.as_str()))
                    .with(Atom::string(value.as_str())),
            );
        }

        if !self.variants.is_empty() {
            let mut variants = List::named("variants")?;

            for variant in &self.variants {
                let mut entry = List::named("variant")?.with(pair("name", &variant.name, ctx)?);

                if !variant.description.is_empty() {
                    entry.push(pair("description", &variant.description, ctx)?);
                }

                variants.push(entry);
            }

            list.push(variants);
        }

        for footprint in &self.footprints {
            list.push(footprint.to_sexpr(ctx)?);
        }

        for drawing in &self.drawings {
            list.push(drawing.to_sexpr(ctx)?);
        }

        for point in &self.points {
            list.push(point.to_sexpr(ctx)?);
        }

        for track in &self.tracks {
            list.push(track.to_sexpr(ctx)?);
        }

        for zone in &self.zones {
            list.push(zone.to_sexpr(ctx)?);
        }

        for group in self.groups.iter().filter(|group| !group.members.is_empty()) {
            list.push(group.to_sexpr(ctx)?);
        }

        for generator in self.generators.iter().filter(|generator| !generator.is_ghost()) {
            list.push(generator.to_sexpr(ctx)?);
        }

        for constraint in self.constraints.iter().filter(|c| !c.members.is_empty()) {
            list.push(constraint.to_sexpr(ctx)?);
        }

        for item in &self.invalid_items {
            list.push(item.value.clone());
        }

        if !self.net_chains.is_empty() {
            let mut chains = List::named("net_chains")?;

            for chain in &self.net_chains {
                let mut members = List::named("members")?;

                for member in &chain.members {
                    members.push(pair("net", member, ctx)?);
                }

                let mut entry =
                    List::named("net_chain")?.with(pair("name", &chain.name, ctx)?).with(members);

                for pad in chain.terminal_pads.iter().take(2) {
                    entry.push(pair("terminal_pad", &pad.to_string(), ctx)?);
                }

                chains.push(entry);
            }

            list.push(chains);
        }

        list.push(pair("embedded_fonts", &self.embedded_fonts, ctx)?);

        // KiCad writes the footprints' files with the board's, the board's first. The board's
        // are copied only if a footprint has a file of another name.
        let mut files = Cow::Borrowed(&self.embedded_files);

        for footprint in &self.footprints {
            for (name, file) in &footprint.embedded_files.files {
                if !files.files.contains_key(name) {
                    files.to_mut().files.insert(name.clone(), file.clone());
                }
            }
        }

        if !files.is_empty() {
            list.push(files.to_sexpr(ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const UUID1: &str = "11111111-1111-1111-1111-111111111111";
    const UUID2: &str = "22222222-2222-2222-2222-222222222222";

    fn decode(src: &str) -> Result<Board, DecodeError> {
        Board::from_sexpr(&parse(src).unwrap(), &Context::default())
    }

    /// Writes `board` and checks that it reads back the same.
    fn written(board: &Board) -> String {
        let value = board.to_sexpr(&Context::default()).unwrap();
        let mut reread = Board::from_sexpr(&value, &Context::default()).unwrap();
        reread.version = board.version;
        assert_eq!(&reread, board, "{value}");
        value.to_string()
    }

    const LAYERS: &str = "(layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (25 \"Edge.Cuts\" user))";

    #[test]
    fn new_board() {
        let board = Board::new();
        let text = written(&board);
        assert!(text.starts_with(&format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator \"kanga-ecad\") (generator_version"
        )));
        assert!(text.contains("(general (thickness 1.6) (legacy_teardrops no)) (paper \"A4\")"));
        assert!(text.ends_with("(embedded_fonts no))"));
        assert_eq!(board.copper_layer_count(), 2);
    }

    #[test]
    fn legacy_nets() {
        let board = decode(&format!(
            "(kicad_pcb (version 20240108) (generator pcbnew) (general (thickness 1.6) (drawings 3)) \
             {LAYERS} (net 0 \"\") (net 1 \"GND\") (net 2 \"VCC\") (net_class \"Default\" \"\") \
             (segment (start 0 0) (end 1 0) (width 0.2) (layer \"F.Cu\") (net 1)) (via (at 1 0) \
             (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net 7)) (zone (net 2) (net_name \
             \"VCC\") (layer \"F.Cu\") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1)))) (net_chains \
             (net_chain (name \"C\") (members (member (net 1)) (net 2) (net 9)))))"
        ))
        .unwrap();
        let nets: Vec<_> = board
            .tracks
            .iter()
            .map(|t| match t {
                TrackItem::Track(track) => track.net.clone(),
                TrackItem::Via(via) => via.net.clone(),
            })
            .collect();
        assert_eq!(nets, [Some(NetRef::Name("GND".into())), None]);
        assert_eq!(board.zones[0].net, Some(NetRef::Name("VCC".into())));
        assert_eq!(board.net_chains[0].members, ["GND", "VCC"]);
        let text = written(&board);
        assert!(!text.contains("(net 1") && !text.contains("net_class"), "{text}");
        assert!(text.contains(
            "(net_chains (net_chain (name \"C\") (members (net \"GND\") (net \"VCC\"))))"
        ));
    }

    #[test]
    fn items_dropped_and_limited() {
        let board = decode(&format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) {LAYERS} \
             (segment (start 0 0) (end 1 0) (layer \"F.SilkS\") (net \"\") (uuid \"{UUID1}\")) \
             (zone (net \"\") (layers \"F.Cu\" \"In1.Cu\") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))) \
             (filled_polygon (layer \"In1.Cu\") (pts (xy 0 0) (xy 1 0) (xy 1 1)))) \
             (zone (net \"\") (layer \"F.Cu\") (polygon (pts))) \
             (footprint \"R\" (layer \"F.Cu\") (zone (net \"\") (layers \"*.Cu\") (polygon (pts \
             (xy 0 0) (xy 1 0) (xy 1 1))))) \
             (gr_line (start 0 0) (end 1 0) (stroke (width 0.1) (type solid)) (layer \"Edge.Cuts\") \
             (uuid \"{UUID2}\")) \
             (group \"g\" (uuid \"33333333-3333-3333-3333-333333333333\") (members \"{UUID1}\")) \
             (group \"h\" (uuid \"44444444-4444-4444-4444-444444444444\") (members \"{UUID2}\" \
             \"55555555-5555-5555-5555-555555555555\")) \
             (generated (uuid \"66666666-6666-6666-6666-666666666666\") (type tuning_pattern) (name \
             \"t\") (layer \"F.Cu\") (members \"{UUID1}\")) \
             (generated (uuid \"77777777-7777-7777-7777-777777777777\") (type via_stitch) (name \
             \"s\") (layer \"B.Cu\") (members)))"
        ))
        .unwrap();

        // The track off copper goes, and with it the group and tuning pattern holding only it.
        assert!(board.tracks.is_empty());
        assert_eq!(board.zones.len(), 1);
        assert_eq!(board.zones[0].layers, LayerSet::of(&[Layer::F_CU]));
        assert!(board.zones[0].filled_polygons.is_empty());
        assert_eq!(board.footprints[0].zones[0].layers, LayerSet::of(&[Layer::F_CU, Layer::B_CU]));

        // A zone left off copper loses its net.
        let off_copper = decode(&format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) {LAYERS} (zone (net \"GND\") \
             (layers \"In1.Cu\" \"Edge.Cuts\") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1)))))"
        ))
        .unwrap();
        assert_eq!(
            (off_copper.zones[0].layers, &off_copper.zones[0].net),
            (LayerSet::of(&[Layer::EDGE_CUTS]), &None)
        );
        written(&off_copper);
        assert_eq!(board.groups.len(), 1);
        assert_eq!(board.groups[0].members.len(), 1);
        assert_eq!(board.generators.len(), 1);
        assert_eq!(board.generators[0].generator_type, "via_stitch");
        written(&board);
    }

    #[test]
    fn vias_and_pads_on_board_copper() {
        let board = decode(&format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) (layers (0 \"F.Cu\" signal) \
             (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal)) \
             (footprint \"R\" (layer \"F.Cu\") (pad \"1\" thru_hole circle (at 0 0) (size 1 1) \
             (drill 0.5) (layers \"*.Cu\") (remove_unused_layers yes))) \
             (via (at 0 0) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (remove_unused_layers \
             yes) (zone_layer_connections \"In1.Cu\" \"In5.Cu\") (padstack (mode custom) (layer \
             \"In1.Cu\" (size 0.5)) (layer \"In7.Cu\" (size 0.4))) (net \"\")))"
        ))
        .unwrap();
        let TrackItem::Via(via) = &board.tracks[0] else { panic!("not a via") };
        let in_ = |n| Layer::inner_copper(n).unwrap();
        assert_eq!(via.zone_layer_connections, LayerSet::of(&[in_(1)]));
        let ViaPadstack::Custom(sizes) = &via.padstack else { panic!("not custom") };
        let mm = PcbCoord::from_mm;
        assert_eq!(
            sizes.iter().map(|(&l, &s)| (l, s)).collect::<Vec<_>>(),
            [(Layer::B_CU, mm(0.6)), (in_(1), mm(0.5)), (in_(2), mm(0.6))]
        );
        assert_eq!(board.footprints[0].pads[0].zone_layer_connections, Some(LayerSet::EMPTY));
        written(&board);
    }

    #[test]
    fn generator_layers() {
        let track = |uuid: &str, layer: &str| {
            format!(
                "(segment (start 0 0) (end 1 0) (layer \"{layer}\") (net \"\") (uuid \"{uuid}\"))"
            )
        };
        let board = decode(&format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) (layers (0 \"F.Cu\" signal) \
             (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal)) {} {} \
             (generated (uuid \"66666666-6666-6666-6666-666666666666\") (type tuning_pattern) (name \
             \"t\") (layer \"F.Cu\") (members \"{UUID1}\")) \
             (generated (uuid \"77777777-7777-7777-7777-777777777777\") (type tuning_pattern) (name \
             \"u\") (layer \"F.Cu\") (members \"{UUID1}\" \"{UUID2}\")))",
            track(UUID1, "In1.Cu"),
            track(UUID2, "B.Cu"),
        ))
        .unwrap();
        assert_eq!(board.generators[0].layer, Layer::inner_copper(1).unwrap());
        // Members on different layers leave the generator's own.
        assert_eq!(board.generators[1].layer, Layer::F_CU);
        assert_eq!(board.copper_layer_count(), 4);
        written(&board);
    }

    #[test]
    fn header_and_variants() {
        let board = decode(&format!(
            "(kicad_pcb (version 20241229) (host pcbnew \"8.0\") (general (thickness 1.2) \
             (legacy_teardrops)) (paper \"User\" 100 2000) (title_block (title \"T\")) {LAYERS} \
             (property \"B\" \"2\") (property \"A\" \"1\") (property \"A\" \"x\") (variants \
             (variant (name \"V1\")) (variant (name \"v1\") (description \"d\")) (variant (name \
             \"< default >\")) (variant (description \"no name\"))) (embedded_fonts yes))"
        ))
        .unwrap();
        assert_eq!(board.generator, "pcbnew");
        assert!(board.legacy_teardrops && board.embedded_fonts);
        assert_eq!(board.thickness, PcbCoord::from_mm(1.2));
        assert_eq!(board.properties.get("A").map(String::as_str), Some("1"));
        assert_eq!(board.variants, [BoardVariant { name: "V1".into(), description: "d".into() }]);
        let text = written(&board);
        assert!(text.contains("(paper \"User\" 100 1219.2)"), "{text}");
        assert!(text.contains(
            "(property \"A\" \"1\") (property \"B\" \"2\") (variants (variant (name \"V1\") \
             (description \"d\")))"
        ));
    }

    #[test]
    fn embedded_files() {
        let file = |name: &str, data: &str| {
            format!("(file (name \"{name}\") (type model) (data |{data}|) (checksum \"00\"))")
        };
        let board = decode(&format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) {LAYERS} (footprint \"R\" \
             (layer \"F.Cu\") (embedded_files {} {})) (embedded_files {}))",
            file("a.step", "KLUv"),
            file("b.step", "KLUw"),
            file("a.step", "KLUx"),
        ))
        .unwrap();

        // The footprint's file of another name is listed with the board's, with the footprint's
        // data; where both have a name, the board's data is kept.
        let names: Vec<_> = board.embedded_files.files.keys().map(String::as_str).collect();
        assert_eq!(names, ["a.step", "b.step"]);
        assert_eq!(board.embedded_files.files["a.step"].data, "KLUx");
        assert_eq!(board.embedded_files.files["b.step"].data, "KLUw");
        assert!(board.footprints[0].embedded_files.files["b.step"].data.is_empty());
        written(&board);

        // A footprint whose files cannot be read still loads, without them, leniently too.
        let source = format!(
            "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) {LAYERS} (footprint \"R\" \
             (layer \"F.Cu\") (embedded_files (file (type font)))))"
        );
        let board = Board::parse(&source).unwrap();
        assert!(board.embedded_files.is_empty());
        assert_eq!(Board::parse_lenient(&source).unwrap(), board);

        // A footprint added with data of its own has it written with the board's files.
        let mut board = Board::new();
        let footprint = kanga_kicad_footprint::FootprintFile::parse(&format!(
            "(footprint \"R\" (version {BOARD_VERSION}) (generator x) (layer \"F.Cu\") \
             (embedded_files {}))",
            file("c.step", "KLUy")
        ))
        .unwrap()
        .footprint;
        assert_eq!(footprint.embedded_files.files["c.step"].data, "KLUy");
        board.footprints.push(footprint);
        let text = board.to_sexpr(&Context::default()).unwrap().to_string();
        assert!(
            text.contains("(embedded_files (file (name \"c.step\") (type model) (data |KLUy|)"),
            "{text}"
        );
    }

    #[test]
    fn lenient_keeps_unreadable_items() {
        const UUID3: &str = "33333333-3333-3333-3333-333333333333";
        let source = |version: u32| {
            format!(
                "(kicad_pcb (version {version}) (generator pcbnew) {LAYERS}
                 (footprint \"R\" (layer \"F.Cu\") (uuid \"{UUID1}\") (pad \"1\" bogus))
                 (segment (start 0 0) (end 1 0) (width 0.2) (layer \"F.Cu\") (net \"GND\") \
                 (uuid \"{UUID2}\"))
                 (gr_line (start 0 0) (bogus))
                 (future_item 1 2)
                 (group \"g\" (uuid \"44444444-4444-4444-4444-444444444444\") (members \"{UUID1}\" \
                 \"{UUID3}\"))
                 (net_chains (net_chain (name \"C\") (members (net \"GND\") (net \"VCC\")) \
                 (terminal_pad \"{UUID3}\"))))"
            )
        };
        let text = source(BOARD_VERSION);
        assert!(Board::parse(&text).is_err());

        let board = Board::parse_lenient(&text).unwrap();
        assert_eq!((board.tracks.len(), board.footprints.len()), (1, 0));
        let heads: Vec<_> = board
            .invalid_items
            .iter()
            .map(|item| item.value.as_list().unwrap().head().unwrap().to_owned())
            .collect();
        assert_eq!(heads, ["footprint", "gr_line", "future_item"]);
        assert!(board.invalid_items.iter().all(|item| item.location.is_some()));

        // The group keeps the unreadable footprint but not what is missing. The net chain keeps
        // everything, as the footprint may be what has the net and the pad.
        assert_eq!(board.groups[0].members, [UUID1.parse().unwrap()]);
        assert_eq!(board.net_chains[0].members, ["GND", "VCC"]);
        assert_eq!(board.net_chains[0].terminal_pads.len(), 1);

        // Nothing is lost by saving.
        let written = board.to_kicad_string().unwrap();
        let mut reread = Board::parse_lenient(&written).unwrap();
        assert_eq!(reread.invalid_items.len(), 3);

        for (ours, theirs) in reread.invalid_items.iter().zip(&board.invalid_items) {
            assert_eq!(ours.value.to_string(), theirs.value.to_string());
        }

        reread.invalid_items = board.invalid_items.clone();
        assert_eq!(reread, board);

        // What an older version meant could be read differently in the current one.
        let mut older = Board::parse_lenient(&source(20250101)).unwrap();
        let error = older.to_kicad_string().unwrap_err().to_string();
        assert!(error.contains("version 20250101"), "{error}");
        older.invalid_items.clear();
        assert!(older.to_kicad_string().is_ok());
    }

    #[test]
    fn generators_with_unreadable_members_keep_their_layer() {
        let source = |bad: &str| {
            format!(
                "(kicad_pcb (version {BOARD_VERSION}) (generator pcbnew) (layers (0 \"F.Cu\" \
                 signal) (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal)) \
                 (segment (start 0 0) (end 1 0) (layer \"In1.Cu\") (net \"\") (uuid \"{UUID1}\")) \
                 (segment (start 0 0) (end 1 0) (layer \"In1.Cu\") (net \"\") (uuid \"{UUID2}\") \
                 {bad}) (generated (uuid \"66666666-6666-6666-6666-666666666666\") (type \
                 tuning_pattern) (name \"t\") (layer \"F.Cu\") (members \"{UUID1}\" \"{UUID2}\")))"
            )
        };

        let readable = Board::parse_lenient(&source("")).unwrap();
        assert_eq!(readable.generators[0].layer, Layer::inner_copper(1).unwrap());

        let unreadable = Board::parse_lenient(&source("(bogus)")).unwrap();
        assert_eq!(unreadable.invalid_items.len(), 1);
        assert_eq!(unreadable.generators[0].members.len(), 2);
        assert_eq!(unreadable.generators[0].layer, Layer::F_CU);
    }

    #[test]
    fn lenient_still_fails() {
        for src in [
            "(kicad_pcb".to_owned(),
            "(kicad_pcb (version 20200101))".to_owned(),
            format!("(kicad_pcb (version {}))", BOARD_VERSION + 1),
            format!("(kicad_pcb (version {BOARD_VERSION}) stray)"),
            format!("(kicad_pcb (version {BOARD_VERSION}) (layers (0 \"Bogus\" signal)))"),
        ] {
            assert!(Board::parse_lenient(&src).is_err(), "{src}");
        }
    }

    #[test]
    fn errors() {
        for src in [
            "(kicad_pcb (generator pcbnew))".to_owned(),
            "(kicad_pcb (version 20200101))".to_owned(),
            format!("(kicad_pcb (version {}))", BOARD_VERSION + 1),
            format!("(kicad_pcb (version {BOARD_VERSION}) (bogus 1))"),
            format!("(kicad_pcb (version {BOARD_VERSION}) stray)"),
            format!("(kicad_pcb (version {BOARD_VERSION}) (general (area (1 2))))"),
            format!("(kicad_pcb (version {BOARD_VERSION}) (variants (other)))"),
            "(kicad_sch (version 20250114))".to_owned(),
        ] {
            assert!(decode(&src).is_err(), "{src}");
        }
    }
}
