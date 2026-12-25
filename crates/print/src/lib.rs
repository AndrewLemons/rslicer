#![doc = include_str!("../README.md")]

mod context;
mod flow;
mod heights;
mod ids;
mod job;
mod layers;
mod role;
mod surface;
mod toolpaths;

pub use context::{Nozzle, ObjectContext, RegionContext, Tools, region_filaments};
pub use flow::{Flow, FlowError, FlowRole};
pub use heights::{
    Contact, FacetSlopes, HeightEdit, HeightError, HeightProfile, HeightRange, Knot, LayerPlan, LayerSpan,
    MAX_LAYERS, PlanOptions, Raft, SlicingParams, Smoothing,
};
pub use ids::{FilamentId, IslandId, LayerId, ObjectId, RegionId, ToolId};
pub use job::{
    CancelToken, Job, Listener, Painted, Severity, SliceError, SupportReason, Warning, ZoneTrouble,
};
pub use layers::{
    Hazards, IslandFinder, IslandLayer, Layered, ObjectLayers, Output, SupportLayer, WallAreas,
};
pub use role::{Role, Roles};
pub use surface::{AreaSlice, RegionAreas, Surface, SurfaceKind, Surfaces};
pub use toolpaths::{
    ChainBuf, ChainInfo, ChainPoint, ChainRef, ChainWriter, GroupInfo, GroupRef, GroupWriter, Lift, Line,
    Order, PathRef, PathStyle, Scarf, ScarfParams, Stroke, StrokeWidth, Toolpaths, coverage,
};
