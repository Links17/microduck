//! ONNX policy metadata and the static contract gate.
//!
//! `onnx` reads only the graph's declared inputs and outputs; `policy` decides
//! whether they are a model this studio can offer. Both are pure, so they live
//! in L0 and can be called from the app, the runtime or a headless check.

mod onnx;
mod policy;

pub use onnx::{Dimension, ElementType, ModelTensor, OnnxModel, parse};
pub use policy::{CONTRACTS, LEGACY, LstmState, MOUTH_V1, PolicyContract, PolicyShape, check};
