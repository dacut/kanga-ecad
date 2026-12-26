//! Symbols' places on sheets.

use {crate::PinOrientation, kanga_kicad_common::Point};

/// Where a symbol is on a sheet, and how it is turned and mirrored (KiCad's `TRANSFORM`).
///
/// The Y axis points up in symbols and down on sheets. This converts from one to the other.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Placement {
    /// The first row, then the second, of the matrix that turns the symbol. It is applied to
    /// positions with *y* pointing down. All are -1, 0, or 1.
    pub matrix: [i8; 4],

    /// Where the symbol's origin is on the sheet.
    pub origin: Point,
}

impl Default for Placement {
    /// At the sheet's origin, upright.
    fn default() -> Self {
        Self { matrix: [1, 0, 0, 1], origin: Point::default() }
    }
}

impl Placement {
    /// Turns a direction, or a position relative to the symbol's origin. It has *y* pointing down
    /// both before and after.
    pub fn turn(&self, [x, y]: [i64; 2]) -> [i64; 2] {
        let [x1, y1, x2, y2] = self.matrix.map(i64::from);
        [x1 * x + y1 * y, x2 * x + y2 * y]
    }

    /// Where something that is at a position with *y* pointing down, relative to the symbol's
    /// origin, is on the sheet.
    pub fn move_to_sheet(&self, position: [i64; 2]) -> [i64; 2] {
        let [x, y] = self.turn(position);
        [self.origin.x.to_i64() + x, self.origin.y.to_i64() + y]
    }

    /// Where a point of the symbol is on the sheet.
    pub fn place(&self, point: Point) -> [i64; 2] {
        self.move_to_sheet([point.x.to_i64(), -point.y.to_i64()])
    }

    /// Whether horizontal lines of the symbol are vertical on the sheet.
    pub fn swaps_axes(&self) -> bool {
        self.matrix[1] != 0
    }

    /// Whether the symbol is seen from behind.
    pub fn is_mirrored(&self) -> bool {
        let [x1, y1, x2, y2] = self.matrix;
        x1 * y2 - y1 * x2 < 0
    }

    /// The direction of a pin on the sheet.
    pub fn orient(&self, orientation: PinOrientation) -> PinOrientation {
        let direction = match orientation {
            PinOrientation::Right => [1, 0],
            PinOrientation::Left => [-1, 0],
            PinOrientation::Up => [0, -1],
            PinOrientation::Down => [0, 1],
        };
        match self.turn(direction).map(i64::signum) {
            [1, _] => PinOrientation::Right,
            [-1, _] => PinOrientation::Left,
            [_, -1] => PinOrientation::Up,
            _ => PinOrientation::Down,
        }
    }
}
