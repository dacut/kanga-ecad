//! Symbols and their fields.

use {
    crate::{
        Drawing, SchematicLayer, SheetPart, position,
        sheet::cross,
        text::{effects_to_draw, measured_style},
        vector,
    },
    kanga_kicad_common::{
        Angle, Budget, CustomProperties, HorizontalAlign, Loan, Property, SchCoord, Uuid,
        VerticalAlign,
    },
    kanga_kicad_design::DesignText,
    kanga_kicad_scene_shape::{
        Bezier, Canvas, Vector, draw_text, is_vertical, paint, polyline, text_bounds,
    },
    kanga_kicad_scene_symbol::{
        DrawOptions, LineOptions, SymbolBounds, SymbolItem, SymbolLayer, placed_symbol,
    },
    kanga_kicad_schematic::{PlacedPin, PlacedSymbol},
    kanga_kicad_symbol::{
        DrawItem, Pin, PinType, Placement, Power, Symbol, Text, TextBox, Unit, unescape_within,
    },
    kanga_scene::{Bounds, Geometry, ItemId, Paint, Shape, Stroke},
    std::{
        borrow::Cow,
        collections::{BTreeMap, VecDeque},
    },
};

impl Drawing<'_> {
    /// Adds a symbol: the one at an index in the design's.
    pub(crate) fn symbol(&mut self, index: usize) {
        let design = self.design;
        let budget = design.budget();
        let use_ = &design.symbols[index];
        let placed = use_.symbol;
        let placement = placed.placement();

        // Unlike this, those that are only in a sheet that is not to be fitted look normal.
        let not_fitted = use_.own_attributes.dnp;

        if let Some(definition) = use_.variant_lib_symbol.or(use_.lib_symbol) {
            let unit = u32::try_from(use_.unit).unwrap_or(0);
            let body_style = u32::try_from(placed.body_style).unwrap_or(0);

            let mut items = self.placed_items(index, unit, body_style);

            let options = DrawOptions {
                // KiCad does not use the schematic's width here.
                lines: LineOptions { width: SchCoord::from_mils(6), ..self.options.lines },
                text_width: self.options.lines.width,
                text_offset_ratio: self.options.text_offset_ratio,
                pin_symbol_size: self.options.pin_symbol_size,
                hidden_pins: self.options.hidden_pins,
                hidden_fields: self.options.hidden_fields,
            };
            let placed_item = |part, item| items.next(part, item);
            let parts = placed_symbol(
                definition,
                unit,
                body_style,
                placed_item,
                &placement,
                &options,
                budget,
            );

            let mut pins = std::mem::take(&mut items.pins).into_iter();
            drop(items);

            // The shapes move from one list to another, where they are charged already.
            let count = parts.iter().map(|(_, shapes)| shapes.len()).sum::<usize>();
            let bytes =
                [count * size_of::<Shape>(), pins.len() * size_of::<(ItemId, Vec<Shape>)>()];
            let Ok(_loan) = budget.lend(bytes[0].saturating_add(bytes[1])) else { return };
            let is_pin = |part: &SymbolItem| match *part {
                SymbolItem::Drawing(unit, item) => {
                    definition.units[unit as usize].items[item as usize].as_pin().is_some()
                }
                SymbolItem::Field(_) => false,
            };
            let others = parts.iter().filter(|(part, _)| !is_pin(part));
            let mut body = Vec::with_capacity(others.map(|(_, shapes)| shapes.len()).sum());
            let mut pin_parts = Vec::with_capacity(pins.len());

            for (part, mut shapes) in parts {
                for shape in &mut shapes {
                    shape.layer =
                        SchematicLayer::from(SymbolLayer::ALL[shape.layer as usize]).into();
                }
                if is_pin(&part) {
                    pin_parts.extend(pins.next().map(|id| (id, shapes)));
                } else {
                    body.extend(shapes);
                }
            }

            self.push_part(ItemId(placed.uuid.0), None, not_fitted, body);
            for (id, shapes) in pin_parts {
                self.push_part(id, Some(placed.uuid), not_fitted, shapes);
            }

            if not_fitted
                && self.options.not_fitted_markers
                && let Some(area) =
                    SymbolBounds::new(definition, unit, body_style, &placement, budget)
            {
                // Not faded, unlike the rest.
                let cross = cross(area.body, area.with_pins);
                let id = SheetPart::Cross.id(placed.uuid);
                self.push_part(id, Some(placed.uuid), false, vec![cross]);
            }
        }

        let is_label = use_.lib_symbol.is_some_and(is_like_label);
        for (field_index, field) in placed.properties.iter().enumerate() {
            if field.hidden && !self.options.hidden_fields {
                continue;
            }
            let text = self.text().shown_field_at(index, field_index).unwrap_or_default();
            let text = self.with_name(field, text.into());
            let mut canvas = self.canvas();
            self.symbol_field(&mut canvas, placed, &placement, field, &text);
            if is_label && field.name == "Value" {
                let area = placed_field_bounds(placed, &placement, field, &text, budget);
                let upright = is_vertical(field.angle) == placement.swaps_axes();
                label_icon(&mut canvas, area, upright);
            }
            let id = SheetPart::Field(field_index as u32).id(placed.uuid);
            let shapes = canvas.shapes;
            self.push_part(id, Some(placed.uuid), not_fitted, shapes);
        }
    }

    /// Prepares to go through the items of a symbol's definition as they are where it is placed.
    fn placed_items(&self, index: usize, unit: u32, body_style: u32) -> PlacedItems<'_> {
        // Pins are recorded for the usual definition. A variant's may have them in another order.
        let use_ = &self.design.symbols[index];
        let definition = use_.lib_symbol.or(use_.variant_lib_symbol);
        let budget = self.design.budget();
        let found = definition.and_then(|definition| use_.placed_pins(definition, budget).ok());
        let (mut usual_pins, pins_loan) = found.unzip();
        if let Some(pins) = &mut usual_pins {
            pins.retain(|pin| pin.part.is_part_of(unit, body_style));
        }
        PlacedItems {
            text: self.text(),
            budget,
            index,
            uuid: use_.symbol.uuid,
            usual_pins: usual_pins.unwrap_or_default().into(),
            _pins_loan: pins_loan,
            item_loan: None,
            pins: Vec::new(),
        }
    }

    fn symbol_field(
        &self,
        canvas: &mut Canvas,
        placed: &PlacedSymbol,
        placement: &Placement,
        field: &Property,
        text: &str,
    ) {
        let layer = match field.name.as_str() {
            "Reference" => SchematicLayer::Reference,
            "Value" => SchematicLayer::Value,
            _ => SchematicLayer::Field,
        };
        let angle = match (placement.swaps_axes(), is_vertical(field.angle)) {
            (false, _) => field.angle,
            (true, true) => Angle::ZERO,
            (true, false) => Angle(90.0),
        };

        // Fields turn with the symbol but stay readable. For that, KiCad finds the area the text
        // covers if it is turned, and centers it there.
        let area = placed_field_bounds(placed, placement, field, text, self.design.budget());
        let center = [area.left + area.width() / 2, area.top + area.height() / 2];
        let mut style = self.field_style(field, angle);
        style.justify.horizontal = HorizontalAlign::Center;
        style.justify.vertical = VerticalAlign::Center;

        let paint = paint(field.effects.font.color);
        draw_text(canvas, layer, paint, text, vector(center), &style);
    }
}

/// Gives the pins of a symbol's definition the names and functions they have where it is placed, and
/// resolves its text.
struct PlacedItems<'a> {
    text: DesignText<'a>,
    budget: &'a Budget,

    /// The index of the symbol in the design's.
    index: usize,

    uuid: Uuid,

    /// The pins of the usual definition that were not found yet.
    usual_pins: VecDeque<PlacedPin<'a>>,
    _pins_loan: Option<Loan<'a>>,

    /// What the last item takes, if it was copied.
    item_loan: Option<Loan<'a>>,

    /// The IDs of the pins so far.
    pins: Vec<ItemId>,
}

impl PlacedItems<'_> {
    /// The next item of the definition. Only those that are different are copied, since definitions
    /// can be large and used very often, and without what is not drawn. This is to be called again
    /// only when the item is gone.
    fn next<'d>(&mut self, part: &Unit, item: &'d DrawItem) -> Cow<'d, DrawItem> {
        let mut placed = Cow::Borrowed(item);
        self.item_loan = None;

        match item {
            DrawItem::Text(text) => {
                if let Some(shown) = self.resolve(&text.text) {
                    let text = Text {
                        text: shown,
                        effects: effects_to_draw(&text.effects),
                        custom_properties: CustomProperties::default(),
                        ..*text
                    };
                    placed = Cow::Owned(DrawItem::Text(text));
                }
            }
            DrawItem::TextBox(text_box) => {
                if let Some(shown) = self.resolve(&text_box.text) {
                    let text_box = TextBox {
                        text: shown,
                        effects: effects_to_draw(&text_box.effects),
                        custom_properties: CustomProperties::default(),
                        ..*text_box
                    };
                    placed = Cow::Owned(DrawItem::TextBox(text_box));
                }
            }
            DrawItem::Pin(pin) => {
                let is_same = |usual: &PlacedPin<'_>| {
                    (usual.part.unit, usual.part.body_style) == (part.unit, part.body_style)
                        && usual.pin.number == pin.number
                        && usual.pin.position == pin.position
                        && usual.pin.electrical_type == pin.electrical_type
                };
                let found = self.usual_pins.iter().position(is_same);
                let Some(usual) = found.and_then(|index| self.usual_pins.remove(index)) else {
                    // KiCad does not use such definitions.
                    let key = pin.number.bytes().chain((self.pins.len() as u32).to_be_bytes());
                    self.pins.push(ItemId(self.uuid.derive(key).0));
                    return placed;
                };
                self.pins.push(ItemId(usual.uuid.0));

                let (name, electrical_type, shape) = match (usual.alternate, usual.function()) {
                    (Some(name), Some(function)) => {
                        (name, function.electrical_type, function.shape)
                    }
                    _ => (usual.pin.name.as_str(), pin.electrical_type, usual.pin.shape),
                };
                if (name, electrical_type, shape) != (&pin.name, pin.electrical_type, pin.shape)
                    && let Ok(loan) = self.budget.lend(name.len() + pin.number.len())
                {
                    self.item_loan = Some(loan);
                    placed = Cow::Owned(DrawItem::Pin(Pin {
                        name: name.to_owned(),
                        electrical_type,
                        shape,
                        number: pin.number.clone(),
                        alternates: BTreeMap::new(),
                        custom_properties: CustomProperties::default(),
                        ..*pin
                    }));
                }
            }
            _ => {}
        }
        placed
    }

    /// Text with its variables resolved, or `None` if there are none. KiCad unescapes the result once
    /// more when it draws it, but not text without variables.
    fn resolve(&mut self, text: &str) -> Option<String> {
        if !text.contains("${") && !text.contains("@{") {
            return None;
        }
        let text = unescape_within(text, self.budget);
        let shown = self.text.resolve_symbol_text(self.index, &text);
        self.item_loan = Some(self.budget.lend(shown.len()).ok()?);
        Some(shown)
    }
}

/// The area that a field of a symbol covers on the sheet.
fn placed_field_bounds(
    placed: &PlacedSymbol,
    placement: &Placement,
    field: &Property,
    text: &str,
    budget: &Budget,
) -> Bounds {
    // The position is on the sheet, but what the text covers around it turns with the symbol.
    let area = text_bounds(text, &measured_style(field), is_vertical(field.angle), budget);
    let [x1, y1] = placement.turn([area.left, area.top]);
    let [x2, y2] = placement.turn([area.right, area.bottom]);
    let [x, y] = position(field.position);
    debug_assert_eq!(placement.origin, placed.position);
    Bounds {
        left: x + x1.min(x2),
        top: y + y1.min(y2),
        right: x + x1.max(x2),
        bottom: y + y1.max(y2),
    }
}

/// Whether a symbol works like a local label: a power symbol with one pin that is only for its own
/// sheet.
fn is_like_label(symbol: &Symbol) -> bool {
    let items = symbol.units.iter().flat_map(|unit| &unit.items);
    let mut pins = items.filter_map(DrawItem::as_pin);
    symbol.power == Some(Power::Local)
        && pins.next().is_some_and(|pin| pin.electrical_type == PinType::PowerIn)
        && pins.next().is_none()
}

/// The icon in front of a name that is only for its own sheet: a pin as on maps.
fn label_icon(canvas: &mut Canvas, area: Bounds, upright: bool) {
    let [left, right, bottom] = [area.left, area.right, area.bottom].map(|v| v as f64);
    let [width, height] = [area.width(), area.height()].map(|v| v as f64);
    let (origin, size) = if upright {
        ([left - height / 2.0, bottom - height / 6.0], height / 1.5)
    } else {
        ([right - width / 6.0, bottom + width / 2.0], width / 1.5)
    };

    // As wide as a golden rectangle that is one unit high.
    let across = 0.618_034;
    let place = |[x, y]: Vector| {
        let [x, y] = [(x * size).trunc(), (y * size).trunc()];
        let [x, y] = if upright { [x, y] } else { [y, -x] };
        [origin[0] + x, origin[1] + y]
    };
    let shoulder = -2.0 / 3.0;
    let curves = [
        [[across / 2.0, 0.0], [across / 2.0, -0.25], [0.0, -0.4], [0.0, shoulder]],
        [[0.0, shoulder], [0.0, -1.15], [across, -1.15], [across, shoulder]],
        [[across, shoulder], [across, -0.4], [across / 2.0, -0.25], [across / 2.0, 0.0]],
    ];

    let layer = SchematicLayer::Value;
    let width = (size / 10.0) as u32;
    for curve in curves {
        let points = Bezier(curve.map(place)).flatten();
        canvas.stroke(layer, width, Paint::Layer, polyline(&points, false));
    }
    let center = kanga_kicad_scene_shape::point(place([across / 2.0, shoulder]));
    let radius = (size / 15.0) as u32;
    let circle = Geometry::Circle { center, radius };
    let stroke = Stroke { width, paint: Paint::Layer, dashes: Vec::new() };
    canvas.shape(layer, Some(stroke), Some(Paint::Layer), circle);
}
