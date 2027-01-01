use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Edge {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub(crate) const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Top => "Top",
            Self::Bottom => "Bottom",
        }
    }

    /// Whether a rail on this edge runs from left to right.
    pub(crate) fn horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    /// Whether the screen starts at this edge.
    pub(crate) fn first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }

    /// The edge a rail in this direction is closer to.
    pub(crate) fn closer(horizontal: bool, first: bool) -> Self {
        match (horizontal, first) {
            (false, true) => Self::Left,
            (false, false) => Self::Right,
            (true, true) => Self::Top,
            (true, false) => Self::Bottom,
        }
    }
}
