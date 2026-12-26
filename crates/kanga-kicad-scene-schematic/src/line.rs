//! Lines, and the marks on them.

use {
    crate::{Drawing, SchematicLayer, at, layer::GRAPHIC_LAYERS},
    kanga_kicad_common::{Color, LineStyle, SchCoord, Stroke as KicadStroke},
    kanga_kicad_scene_shape::{Body, Canvas, Vector, draw_shape, paint, point, polyline},
    kanga_kicad_schematic::{BusEntry, Junction, Line, LineKind, NoConnect},
    kanga_kicad_symbol::ShapeStyle,
    kanga_scene::{Geometry, Paint, Stroke},
};

/// The size of marks for no connection.
const NO_CONNECT_SIZE: SchCoord = SchCoord::from_mils(48);

/// How much wider than wires junctions are at least.
const MIN_JUNCTION_RATIO: f64 = 1.7;

impl Drawing<'_> {
    pub(crate) fn line(&mut self, line: &Line) {
        let mut canvas = Canvas::default();
        let ends = [at(line.start), at(line.end)];
        let net = &self.options.net_style;

        match line.kind {
            LineKind::Wire => {
                self.wire(&mut canvas, SchematicLayer::Wire, net.wire_width, &line.stroke, ends);
            }
            LineKind::Bus => {
                self.wire(&mut canvas, SchematicLayer::Bus, net.bus_width, &line.stroke, ends);
            }
            LineKind::Graphic => {
                let style = ShapeStyle { stroke: line.stroke, ..ShapeStyle::default() };
                let endings = Some([&line.start_ending, &line.end_ending]);
                let body = Body::Polyline(ends.into());
                draw_shape(&mut canvas, GRAPHIC_LAYERS, &style, body, endings, &self.options.lines);
            }
        }
        self.push(line.uuid, canvas.shapes);
    }

    /// Draws a line that takes what it does not say from its net.
    fn wire(
        &self,
        canvas: &mut Canvas,
        layer: SchematicLayer,
        default_width: SchCoord,
        stroke: &KicadStroke,
        ends: [Vector; 2],
    ) {
        let net = &self.options.net_style;
        let width = if stroke.width.iu() > 0 { stroke.width } else { default_width };
        let width = self.options.lines.pen_width(u32::try_from(width.iu()).unwrap_or(0));
        let style = match stroke.style {
            LineStyle::Default => net.line_style,
            style => style,
        };
        let dashes = self.options.lines.dashes(style, width);
        let stroke = Stroke { width, paint: self.net_paint(stroke.color), dashes };
        canvas.shape(layer, Some(stroke), None, polyline(&ends, false));
    }

    /// The color of something on a net.
    pub(crate) fn net_paint(&self, own: Option<Color>) -> Paint {
        paint(own.or(self.options.net_style.color))
    }

    pub(crate) fn bus_entry(&mut self, entry: &BusEntry) {
        let mut canvas = Canvas::default();
        let (start, size) = (at(entry.position), at(entry.size));
        let ends = [start, [start[0] + size[0], start[1] + size[1]]];
        let width = self.options.net_style.wire_width;
        self.wire(&mut canvas, SchematicLayer::Wire, width, &entry.stroke, ends);
        self.push(entry.uuid, canvas.shapes);
    }

    pub(crate) fn junction(&mut self, junction: &Junction) {
        let diameter = match junction.diameter.iu() {
            0 => self.options.junction_diameter(),
            // This one is for no junction.
            1 => None,
            diameter => Some(diameter),
        };
        let Some(diameter) = diameter else { return };
        let least = f64::from(self.options.net_style.wire_width.iu()) * MIN_JUNCTION_RATIO;
        let radius = u32::try_from(diameter.max(least as i32) / 2).unwrap_or(0).max(1);

        let mut canvas = Canvas::default();
        let circle = Geometry::Circle { center: point(at(junction.position)), radius };
        canvas.fill(SchematicLayer::Junction, self.net_paint(junction.color), circle);
        self.push(junction.uuid, canvas.shapes);
    }

    pub(crate) fn no_connect(&mut self, mark: &NoConnect) {
        let [x, y] = at(mark.position);
        let size = f64::from(NO_CONNECT_SIZE.iu() / 2);
        let line = |slope: f64| {
            [[x - size, y - size * slope], [x + size, y + size * slope]].map(point).to_vec()
        };
        let width = u32::try_from(self.options.lines.width.iu()).unwrap_or(0);
        let width = self.options.lines.pen_width(width);

        let mut canvas = Canvas::default();
        let cross = Geometry::Lines(vec![line(1.0), line(-1.0)]);
        canvas.stroke(SchematicLayer::NoConnect, width, Paint::Layer, cross);
        self.push(mark.uuid, canvas.shapes);
    }
}
