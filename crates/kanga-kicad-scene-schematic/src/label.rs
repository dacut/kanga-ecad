//! Labels, and the pins of sheets.

use {
    crate::{Drawing, SchematicLayer, line::net_paint, position, vector},
    kanga_kicad_common::{Angle, Font, HorizontalAlign, Property, SchCoord, TextEffects, Uuid},
    kanga_kicad_design::{ItemNets as _, is_label_operating_point},
    kanga_kicad_scene_shape::{draw_text, paint, point, polyline, text_bounds, text_style},
    kanga_kicad_schematic::{
        INTERSHEET_REFS_FIELD, Item, Label, LabelKind, LabelShape, NET_CLASS_FIELD, SheetPin,
        SheetSide,
    },
    kanga_scene::{Bounds, Geometry, ItemId, Shape},
    std::{
        borrow::Cow,
        collections::{BTreeSet, HashMap},
    },
};

/// The size of the shapes of directive labels.
const DIRECTIVE_SIZE: SchCoord = SchCoord::from_mils(20);

/// The space KiCad leaves around global labels for lines, besides the width of their own.
const GLOBAL_LABEL_GAP: i64 = 3;

/// The side of its position that a label's text is on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Side {
    Left,
    Up,
    Right,
    Down,
}

impl Side {
    fn new(angle: Angle, effects: &TextEffects) -> Self {
        let vertical = angle.degrees().rem_euclid(180.0) == 90.0;
        match (vertical, effects.justify.horizontal) {
            (false, HorizontalAlign::Right) => Self::Left,
            (false, _) => Self::Right,
            (true, HorizontalAlign::Right) => Self::Down,
            (true, _) => Self::Up,
        }
    }

    fn is_vertical(self) -> bool {
        matches!(self, Self::Up | Self::Down)
    }

    fn angle(self) -> Angle {
        if self.is_vertical() { Angle(90.0) } else { Angle::ZERO }
    }

    /// The direction from the label to its text.
    fn direction(self) -> [i64; 2] {
        match self {
            Self::Left => [-1, 0],
            Self::Up => [0, -1],
            Self::Right => [1, 0],
            Self::Down => [0, 1],
        }
    }

    /// Turns a point given for a label with its text to the left.
    fn turn(self, [x, y]: [i64; 2]) -> [i64; 2] {
        match self {
            Self::Left => [x, y],
            Self::Up => [-y, x],
            Self::Right => [-x, -y],
            Self::Down => [y, -x],
        }
    }
}

/// What labels and the pins of sheets have in common.
struct Flag<'a> {
    kind: LabelKind,
    layer: SchematicLayer,
    shape: LabelShape,
    pin_length: i64,

    /// The text as it is shown.
    text: String,

    position: [i64; 2],
    side: Side,
    effects: &'a TextEffects,
    id: Uuid,
}

/// The pages that global labels are on, by their text: their numbers in the order of the design, and
/// the indices of the uses of sheets.
pub(crate) type LabelPages = HashMap<String, BTreeSet<(usize, usize)>>;

impl<'a> Drawing<'a> {
    pub(crate) fn label(&mut self, label: &Label) {
        let layer = match label.kind {
            LabelKind::Local => SchematicLayer::LocalLabel,
            LabelKind::Global => SchematicLayer::GlobalLabel,
            LabelKind::Hierarchical => SchematicLayer::HierarchicalLabel,
            LabelKind::Directive => SchematicLayer::Directive,
        };
        let flag = Flag {
            kind: label.kind,
            layer,
            shape: label.shape,
            pin_length: label.pin_length.to_i64(),
            text: self.label_text(label),
            position: position(label.position),
            side: Side::new(label.angle, &label.effects),
            effects: &label.effects,
            id: label.uuid,
        };
        let shapes = self.flag(&flag);
        self.push(label.uuid, shapes);

        let offset = match label.kind {
            LabelKind::Global => self.global_text_offset(&flag),
            _ => [0; 2],
        };
        // The color of a class comes before that of the fields of directive labels.
        let is_directive = label.kind == LabelKind::Directive;
        let class_color = self.class_of(label.uuid).settings.schematic_color;
        let class_color = class_color.filter(|_| is_directive);
        for (index, field) in label.properties.iter().enumerate() {
            let is_reference =
                label.kind == LabelKind::Global && field.name == INTERSHEET_REFS_FIELD;
            if !is_reference {
                let text = self.label_field_text(label, field);
                let layer = match field.name.as_str() {
                    NET_CLASS_FIELD | "Component Class" if label.kind == LabelKind::Local => {
                        SchematicLayer::Directive
                    }
                    _ => SchematicLayer::Field,
                };
                let mut field = Cow::Borrowed(field);
                if class_color.is_some() {
                    field = Cow::Owned(to_place(&field));
                    field.to_mut().effects.font.color = class_color;
                }
                self.field(label.uuid, (index, &field), layer, &text, offset, false);
            }
        }

        if label.kind == LabelKind::Global && self.options.sheet_references.is_some() {
            self.sheet_references(label, &flag, offset);
        }
    }

    /// Adds the references to other sheets, which the project shows or hides for all labels.
    fn sheet_references(&mut self, label: &Label, flag: &Flag<'_>, offset: [i64; 2]) {
        let found = label.properties.iter().position(|p| p.name == INTERSHEET_REFS_FIELD);
        let index = found.unwrap_or(label.properties.len());
        let (mut field, text) = match found {
            Some(index) => {
                let field = &label.properties[index];
                (to_place(field), self.label_field_text(label, field))
            }
            None => {
                let field = Property::new(INTERSHEET_REFS_FIELD, "${INTERSHEET_REFS}");
                let text = self.label_field_text(label, &field);
                (Property { position: label.position, ..field }, text)
            }
        };

        // Until this is placed, it is where the label is.
        let is_only = label.properties.len() <= usize::from(found.is_some());
        if is_only && field.position == label.position {
            let gap = 2 * self.text_offset(flag.effects);
            let along = longer_side(&self.outline_bounds(flag)) + gap;
            let [x, y] =
                [0, 1].map(|axis| flag.position[axis] + flag.side.direction()[axis] * along);
            let limit = |v: i64| SchCoord(v.clamp(i32::MIN.into(), i32::MAX.into()) as i32);
            field.position = kanga_kicad_common::Point { x: limit(x), y: limit(y) };
            field.angle = flag.side.angle();
            field.effects.justify.horizontal = match flag.side {
                Side::Left | Side::Down => HorizontalAlign::Right,
                Side::Right | Side::Up => HorizontalAlign::Left,
            };
        }

        field.hidden = false;
        let layer = SchematicLayer::SheetReference;
        self.field(label.uuid, (index, &field), layer, &text, offset, false);
    }

    /// A label's text as it is shown.
    fn label_text(&self, label: &Label) -> String {
        self.label_variables(self.sheet, label, &self.unescape(&label.text), &|| {
            self.pages_of(label)
        })
    }

    /// The text by which global labels on uses of sheets are matched: the one they show, but
    /// without the pages, which depend on it.
    fn matched_text(&self, sheet: usize, label: &Label) -> String {
        self.label_variables(sheet, label, &self.unescape(&label.text), &|| "?".to_owned())
    }

    fn label_field_text(&self, label: &Label, field: &Property) -> String {
        let text = self.with_name(field, self.unescape(&field.value));
        self.label_variables(self.sheet, label, &text, &|| self.pages_of(label))
    }

    /// Resolves the variables in the text of a label, or of one of its fields, on a use of a sheet.
    fn label_variables(
        &self,
        sheet: usize,
        label: &Label,
        text: &str,
        pages: &dyn Fn() -> String,
    ) -> String {
        if !text.contains("${") && !text.contains("@{") {
            return text.to_owned();
        }

        // Names of nets stay escaped here.
        let net = || self.connectivity.net_name(sheet, label.uuid);
        self.text().resolve_sheet_text_with(sheet, text, |name| match name {
            "INTERSHEET_REFS" if label.kind == LabelKind::Global => Some(pages()),
            "CONNECTION_TYPE"
                if matches!(label.kind, LabelKind::Global | LabelKind::Hierarchical) =>
            {
                Some(connection_type(label.shape).to_owned())
            }
            // There are no results of a simulation to show.
            name if is_label_operating_point(name) => {
                let result = match net() {
                    // Nothing is shown for what all voltages are relative to.
                    Some(name) if name.eq_ignore_ascii_case("GND") || name == "0" => "",
                    Some(_) => "--",
                    None => "?",
                };
                Some(result.to_owned())
            }
            "NET_NAME" => Some(net().unwrap_or_default().to_owned()),
            "SHORT_NET_NAME" => {
                let name = self.connectivity.short_net_name(sheet, label.uuid);
                Some(name.unwrap_or_default().to_owned())
            }
            "NET_CLASS" => {
                let name = self.connectivity.net_class(sheet, label.uuid);
                Some(name.unwrap_or_default().to_owned())
            }
            _ => {
                // Variables in this are resolved next, and those that are escaped are kept.
                let field = label.properties.iter().find(|field| field.name == name)?;
                Some(self.unescape(&field.value))
            }
        })
    }

    /// The pages that a global label is on.
    fn pages_of(&self, label: &Label) -> String {
        let Some(options) = &self.options.sheet_references else { return String::new() };
        let own_page = self.design.sheets[self.sheet].path.virtual_page;
        let pages = self.label_pages.get_or_init(|| self.label_pages());
        let pages = pages.get(&self.matched_text(self.sheet, label)).into_iter().flatten();
        let pages = pages.filter(|(page, _)| options.own_page || *page != own_page);

        let pages = pages.map(|&(_, sheet)| self.design.sheets[sheet].path.page.as_str());
        // The list is copied once.
        let bytes = pages.clone().map(|page| size_of::<&str>() + 2 * (page.len() + 1));
        let bytes = bytes.fold(options.prefix.len() + options.suffix.len(), usize::saturating_add);
        if self.design.budget().lend(bytes).is_err() {
            return String::new();
        }

        let pages: Vec<&str> = pages.collect();
        let list = match pages.as_slice() {
            [first, .., last] if options.short && pages.len() > 2 => format!("{first}..{last}"),
            pages => pages.join(","),
        };
        format!("{}{list}{}", options.prefix, options.suffix)
    }

    /// Finds the pages of all global labels in the design.
    fn label_pages(&self) -> LabelPages {
        let mut pages = LabelPages::new();
        for (index, sheet) in self.design.sheets.iter().enumerate() {
            let page = (sheet.path.virtual_page, index);
            for item in sheet.schematic.into_iter().flat_map(|schematic| &schematic.items) {
                if let Item::Label(label) = item
                    && label.kind == LabelKind::Global
                {
                    let text = self.matched_text(index, label);
                    let entries = size_of::<(String, BTreeSet<(usize, usize)>)>();
                    let bytes = [entries, size_of_val(&page), text.len()];
                    if self.design.budget().spend_all(bytes).is_err() {
                        return pages;
                    }
                    pages.entry(text).or_default().insert(page);
                }
            }
        }
        pages
    }

    /// Adds a pin of a sheet, and gives the area it covers.
    pub(crate) fn sheet_pin(
        &mut self,
        pin: &SheetPin,
        sheet: Uuid,
        text: String,
        edge: i64,
        faded: bool,
    ) -> Bounds {
        // Pins are always at the edge of the sheet. The shape shows how the inside sees it.
        let [x, y] = position(pin.position);
        let (position, angle) = match pin.side {
            SheetSide::Left | SheetSide::Right => ([edge, y], Angle::ZERO),
            SheetSide::Top | SheetSide::Bottom => ([x, edge], Angle(90.0)),
        };
        let shape = match pin.shape {
            LabelShape::Input => LabelShape::Output,
            LabelShape::Output => LabelShape::Input,
            shape => shape,
        };
        let flag = Flag {
            kind: LabelKind::Hierarchical,
            layer: SchematicLayer::SheetPin,
            shape,
            pin_length: 0,
            text,
            position,
            side: Side::new(angle, &pin.effects),
            effects: &pin.effects,
            id: pin.uuid,
        };

        let shapes = self.flag(&flag);
        self.push_part(ItemId(pin.uuid.0), Some(sheet), faded, shapes);
        self.hierarchical_bounds(&flag)
    }

    /// The gap between text and what it is about.
    fn text_offset(&self, effects: &TextEffects) -> i64 {
        (self.options.text_offset_ratio * f64::from(effects.font.size.height.iu())).round() as i64
    }

    /// The space between the text of a global label and its outline.
    fn margin(&self, effects: &TextEffects) -> i64 {
        (self.options.label_size_ratio * f64::from(effects.font.size.height.iu())).round() as i64
    }

    fn global_text_offset(&self, flag: &Flag<'_>) -> [i64; 2] {
        let height = flag.effects.font.size.height.to_i64();
        let arrow = match flag.shape {
            LabelShape::Input | LabelShape::Bidirectional | LabelShape::TriState => height * 3 / 4,
            _ => 0,
        };
        let along = self.margin(flag.effects) + arrow;

        // This makes up for the space that fonts leave for lines above capital letters.
        let across = (height as f64 * 0.0715) as i64;
        let [x, y] = flag.side.direction().map(|direction| direction * along);
        if flag.side.is_vertical() { [x + across, y] } else { [x, y + across] }
    }

    fn flag(&self, flag: &Flag<'_>) -> Vec<Shape> {
        let mut canvas = self.canvas();
        let style = self.options.text_style(flag.effects, flag.side.angle());
        let own_width = text_style(flag.effects, Angle::ZERO, SchCoord(0)).stroke_width;

        let offset = match flag.kind {
            LabelKind::Global => self.global_text_offset(flag),
            LabelKind::Hierarchical => {
                let along = self.text_offset(flag.effects) + flag.effects.font.size.width.to_i64();
                flag.side.direction().map(|direction| direction * along)
            }
            LabelKind::Local | LabelKind::Directive => {
                let across = self.text_offset(flag.effects) + i64::from(own_width);
                if flag.side.is_vertical() { [-across, 0] } else { [0, -across] }
            }
        };
        let position = [0, 1].map(|axis| flag.position[axis] + offset[axis]);
        let color = flag.effects.font.color;
        let layer = if self.is_on_bus(flag.id) { SchematicLayer::Bus } else { flag.layer };
        let paint_text = net_paint(color, self.class_of(flag.id));
        draw_text(&mut canvas, layer, paint_text, &flag.text, vector(position), &style);

        let width = u32::try_from(style.stroke_width).unwrap_or(0);
        let paint = paint(color);
        let outline = self.outline(flag);
        let Some(&[start, end, center]) = outline.first_chunk() else { return canvas.shapes };

        if matches!(flag.shape, LabelShape::Dot | LabelShape::Round) {
            let line = polyline(&[start, end].map(vector), false);
            canvas.stroke(flag.layer, width, paint, line);

            let radius = (center[0] - end[0]).abs().max((center[1] - end[1]).abs());
            let radius = u32::try_from(radius).unwrap_or(0);
            let circle = Geometry::Circle { center: point(vector(center)), radius };
            if flag.shape == LabelShape::Dot {
                canvas.fill(flag.layer, paint, circle);
            } else {
                canvas.stroke(flag.layer, width, paint, circle);
            }
        } else {
            let points: Vec<_> = outline.into_iter().map(vector).collect();
            canvas.stroke(flag.layer, width, paint, polyline(&points, true));
        }
        canvas.shapes
    }

    /// The corners of the shape of a label. For round ones, these are the ends of a line and the
    /// center of the circle at its end.
    fn outline(&self, flag: &Flag<'_>) -> Vec<[i64; 2]> {
        let points = match flag.kind {
            LabelKind::Local => Vec::new(),
            LabelKind::Global => self.global_outline(flag),
            LabelKind::Hierarchical => hierarchical_outline(flag),
            LabelKind::Directive => directive_outline(flag),
        };
        let place = |point: [i64; 2]| {
            let [x, y] = flag.side.turn(point);
            [flag.position[0] + x, flag.position[1] + y]
        };
        points.into_iter().map(place).collect()
    }

    fn global_outline(&self, flag: &Flag<'_>) -> Vec<[i64; 2]> {
        // The default width of lines does not matter for this.
        let style = text_style(flag.effects, Angle::ZERO, SchCoord(0));
        let width = text_bounds(&flag.text, &style, false, self.design.budget()).width();
        let margin = self.margin(flag.effects);
        let half = flag.effects.font.size.height.to_i64() / 2 + margin;

        let gap = i64::from(style.stroke_width) + GLOBAL_LABEL_GAP;
        let (length, height) = (width + 2 * margin + gap, half + gap);
        let (start, end) = match flag.shape {
            LabelShape::Input => (half, 0),
            LabelShape::Output => (0, half),
            LabelShape::Bidirectional | LabelShape::TriState => (half, half),
            _ => (0, 0),
        };
        vec![
            [0, 0],
            [-start, -height],
            [-start - length, -height],
            [-start - length - end, 0],
            [-start - length, height],
            [-start, height],
        ]
    }

    fn outline_bounds(&self, flag: &Flag<'_>) -> Bounds {
        let points = self.outline(flag).into_iter();
        let bounds = points.map(|[x, y]| Bounds { left: x, top: y, right: x, bottom: y });
        let [x, y] = flag.position;
        let empty = Bounds { left: x, top: y, right: x, bottom: y };
        let own_width = text_style(flag.effects, Angle::ZERO, SchCoord(0)).stroke_width;
        bounds.reduce(Bounds::union).unwrap_or(empty).inflate(i64::from(own_width / 2))
    }

    /// The area KiCad takes a hierarchical label or the pin of a sheet to cover.
    fn hierarchical_bounds(&self, flag: &Flag<'_>) -> Bounds {
        /// The size of the marks for ends that are not connected.
        const MARK: SchCoord = SchCoord::from_mils(12);

        let style = text_style(flag.effects, Angle::ZERO, SchCoord(0));
        let height = flag.effects.font.size.height.to_i64()
            + i64::from(style.stroke_width)
            + self.text_offset(flag.effects);
        let text = text_bounds(&flag.text, &style, false, self.design.budget());
        let (near, far) = (MARK.to_i64(), MARK.to_i64() - text.width() - height);
        let corners = [[near, -height / 2], [far, height - height / 2]].map(|p| flag.side.turn(p));
        let [[x1, y1], [x2, y2]] = corners;
        let [x, y] = flag.position;
        Bounds {
            left: x + x1.min(x2),
            top: y + y1.min(y2),
            right: x + x1.max(x2),
            bottom: y + y1.max(y2),
        }
    }
}

/// A field without its text, which can be long, to draw that some other way.
fn to_place(field: &Property) -> Property {
    Property {
        position: field.position,
        angle: field.angle,
        hidden: field.hidden,
        effects: TextEffects {
            font: Font { face: None, ..field.effects.font },
            hyperlink: None,
            ..field.effects
        },
        ..Property::new("", "")
    }
}

fn longer_side(bounds: &Bounds) -> i64 {
    bounds.width().max(bounds.height())
}

fn hierarchical_outline(flag: &Flag<'_>) -> Vec<[i64; 2]> {
    let half = flag.effects.font.size.height.to_i64() / 2;
    let points: &[[i64; 2]] = match flag.shape {
        LabelShape::Input => &[[0, 0], [-1, -1], [-2, -1], [-2, 1], [-1, 1]],
        LabelShape::Output => &[[-2, 0], [-1, 1], [0, 1], [0, -1], [-1, -1]],
        LabelShape::Bidirectional | LabelShape::TriState => &[[0, 0], [-1, -1], [-2, 0], [-1, 1]],
        _ => &[[0, -1], [-2, -1], [-2, 1], [0, 1]],
    };
    points.iter().map(|point| point.map(|v| v * half)).collect()
}

fn directive_outline(flag: &Flag<'_>) -> Vec<[i64; 2]> {
    let (size, length) = (DIRECTIVE_SIZE.to_i64(), flag.pin_length);
    match flag.shape {
        LabelShape::Dot => {
            let size = (size as f64 * 0.7).round() as i64;
            vec![[0, 0], [0, length - size], [0, length]]
        }
        LabelShape::Round => vec![[0, 0], [0, length - size], [0, length]],
        LabelShape::Diamond => vec![
            [0, 0],
            [0, length - size],
            [-2 * size, length],
            [0, length + size],
            [2 * size, length],
            [0, length - size],
        ],
        LabelShape::Rectangle => {
            let size = (size as f64 * 0.8).round() as i64;
            vec![
                [0, 0],
                [0, length - size],
                [-2 * size, length - size],
                [-2 * size, length + size],
                [2 * size, length + size],
                [2 * size, length - size],
                [0, length - size],
            ]
        }
        _ => Vec::new(),
    }
}

fn connection_type(shape: LabelShape) -> &'static str {
    match shape {
        LabelShape::Input => "Input",
        LabelShape::Output => "Output",
        LabelShape::Bidirectional => "Bidirectional",
        LabelShape::TriState => "Tri-State",
        LabelShape::Passive => "Passive",
        _ => "???",
    }
}
