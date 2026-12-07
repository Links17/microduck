//! The policy contract a model must satisfy before the studio offers it.
//!
//! Two widths are accepted: `mouth-v1`, the training repository's 65-observation
//! / 15-action contract where the mouth is an action, and the legacy 61/14
//! contract `robotd` still deploys. The rules mirror `duck-control`'s
//! load-time check — float32 tensors, a batch of one, a feed-forward
//! `obs -> action` graph or the explicit-state `obs/h_in/c_in ->
//! actions/h_out/c_out` LSTM graph — because a model that passes here and
//! fails on the robot is worse than refusing it now.
//!
//! The check is static: it reads the declared graph metadata, not the
//! initializers, so it cannot prove the graph runs. `robotd` remains the final
//! gate.

use super::onnx::{Dimension, ElementType, ModelTensor, OnnxModel};
use crate::{Error, ErrorCode, Result};

/// A model's declared LSTM state layout. Both matrices are `[layers, 1, hidden]`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LstmState {
    pub layers: usize,
    pub hidden: usize,
}

/// One accepted observation/action pair.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolicyContract {
    pub name: &'static str,
    pub observation: usize,
    pub action: usize,
}

/// The training repository's current contract: the mouth is one more action.
pub const MOUTH_V1: PolicyContract = PolicyContract {
    name: "mouth-v1",
    observation: 65,
    action: 15,
};

/// The contract `robotd` deploys today.
pub const LEGACY: PolicyContract = PolicyContract {
    name: "legacy",
    observation: 61,
    action: 14,
};

pub const CONTRACTS: [PolicyContract; 2] = [MOUTH_V1, LEGACY];

/// What the gate accepted, for the caller to show and store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolicyShape {
    pub contract: PolicyContract,
    pub recurrent: bool,
    pub state: Option<LstmState>,
}

const MAX_STATE_ELEMENTS: usize = 1_048_576;

/// Match the declared graph to one contract and validate every tensor the
/// runtime will feed or read.
pub fn check(model: &OnnxModel) -> Result<PolicyShape> {
    let observation = named(&model.inputs, "input", "obs")?;
    let observation_width = matrix_width(observation, "observation")?;
    let contract = CONTRACTS
        .iter()
        .copied()
        .find(|contract| contract.observation == observation_width)
        .ok_or_else(|| {
            invalid(format!(
                "observation width is {observation_width}, expected {} ({}) or {} ({})",
                MOUTH_V1.observation, MOUTH_V1.name, LEGACY.observation, LEGACY.name
            ))
        })?;

    let (recurrent, state) = match (model.inputs.len(), model.outputs.len()) {
        (1, 1) => (false, None),
        (3, 3) => (true, Some(check_state(model)?)),
        (inputs, outputs) => {
            return Err(invalid(format!(
                "policy has {inputs} input(s) and {outputs} output(s), expected \
                 obs -> actions or obs/h_in/c_in -> actions/h_out/c_out"
            )));
        }
    };

    let action = if recurrent {
        named(&model.outputs, "output", "actions")?
    } else {
        first_output(model)?
    };
    let action_width = matrix_width(action, "action")?;
    if action_width != contract.action {
        return Err(invalid(format!(
            "action width is {action_width}, expected {} ({})",
            contract.action, contract.name
        )));
    }

    Ok(PolicyShape {
        contract,
        recurrent,
        state,
    })
}

fn check_state(model: &OnnxModel) -> Result<LstmState> {
    let mut layouts = Vec::with_capacity(4);
    for (tensors, kind, name) in [
        (&model.inputs, "input", "h_in"),
        (&model.inputs, "input", "c_in"),
        (&model.outputs, "output", "h_out"),
        (&model.outputs, "output", "c_out"),
    ] {
        let tensor = named(tensors, kind, name)?;
        let (layers, hidden) = state_layout(tensor)?;
        layouts.push((layers, hidden));
    }
    let (layers, hidden) = layouts[0];
    if layouts.iter().any(|layout| *layout != (layers, hidden)) {
        return Err(invalid(format!(
            "LSTM state shapes {layouts:?} do not match"
        )));
    }
    layers
        .checked_mul(hidden)
        .filter(|elements| *elements <= MAX_STATE_ELEMENTS)
        .ok_or_else(|| {
            invalid(format!(
                "LSTM state has {layers} x {hidden} elements, expected at most {MAX_STATE_ELEMENTS}"
            ))
        })?;
    Ok(LstmState { layers, hidden })
}

fn state_layout(tensor: &ModelTensor) -> Result<(usize, usize)> {
    require_float(tensor)?;
    if tensor.dimensions.len() != 3 {
        return Err(invalid(format!(
            "{}: LSTM state rank is {}, expected 3",
            tensor.name,
            tensor.dimensions.len()
        )));
    }
    let layers = positive(&tensor.dimensions[0], &tensor.name, "layer count")?;
    if !dynamic_batch(&tensor.dimensions[1]) {
        return Err(invalid(format!(
            "{}: LSTM state batch is {}, expected 1 or dynamic",
            tensor.name, tensor.dimensions[1]
        )));
    }
    let hidden = positive(&tensor.dimensions[2], &tensor.name, "hidden width")?;
    Ok((layers, hidden))
}

/// A two-dimensional tensor with a batch of one and a fixed positive width.
fn matrix_width(tensor: &ModelTensor, what: &str) -> Result<usize> {
    require_float(tensor)?;
    if tensor.dimensions.len() != 2 {
        return Err(invalid(format!(
            "{}: {what} rank is {}, expected 2",
            tensor.name,
            tensor.dimensions.len()
        )));
    }
    if !dynamic_batch(&tensor.dimensions[0]) {
        return Err(invalid(format!(
            "{}: {what} batch is {}, expected 1 or dynamic",
            tensor.name, tensor.dimensions[0]
        )));
    }
    positive(
        &tensor.dimensions[1],
        &tensor.name,
        &format!("{what} width"),
    )
}

fn require_float(tensor: &ModelTensor) -> Result<()> {
    match tensor.element {
        Some(ElementType::Float) => Ok(()),
        Some(other) => Err(invalid(format!(
            "{}: element type is {other}, expected float",
            tensor.name
        ))),
        None => Err(invalid(format!(
            "{}: value is not a float tensor",
            tensor.name
        ))),
    }
}

fn dynamic_batch(dimension: &Dimension) -> bool {
    match dimension {
        Dimension::Fixed(1) | Dimension::Fixed(-1) | Dimension::Symbolic(_) => true,
        Dimension::Fixed(_) | Dimension::Unknown => false,
    }
}

fn positive(dimension: &Dimension, tensor: &str, what: &str) -> Result<usize> {
    match dimension {
        Dimension::Fixed(value) if *value > 0 => Ok(*value as usize),
        _ => Err(invalid(format!(
            "{tensor}: {what} is {dimension}, expected a positive fixed width"
        ))),
    }
}

fn named<'a>(tensors: &'a [ModelTensor], kind: &str, name: &str) -> Result<&'a ModelTensor> {
    tensors
        .iter()
        .find(|tensor| tensor.name == name)
        .ok_or_else(|| invalid(format!("model has no {kind} named {name}")))
}

fn first_output(model: &OnnxModel) -> Result<&ModelTensor> {
    model
        .outputs
        .first()
        .ok_or_else(|| invalid("model has no output"))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::ModelInvalid, message.into())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::onnx;

    fn fixture(name: &str) -> Vec<u8> {
        // The ONNX contract is shared with the daemon. Use its checked-in
        // fixtures rather than a second copy that could drift from generate.py.
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../duck-control/tests/fixtures")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
    }

    fn checked(name: &str) -> Result<PolicyShape> {
        check(&onnx::parse(&fixture(name)).unwrap())
    }

    fn refused(name: &str) -> String {
        checked(name)
            .expect_err("the model should be refused")
            .to_string()
    }

    #[test]
    fn the_feedforward_fixture_passes_the_legacy_contract() {
        let shape = checked("feedforward.onnx").unwrap();
        assert_eq!(shape.contract, LEGACY);
        assert!(!shape.recurrent);
        assert_eq!(shape.state, None);
    }

    #[test]
    fn the_lstm_fixture_passes_the_legacy_contract() {
        let shape = checked("lstm.onnx").unwrap();
        assert_eq!(shape.contract, LEGACY);
        assert!(shape.recurrent);
        assert_eq!(
            shape.state,
            Some(LstmState {
                layers: 1,
                hidden: 2
            })
        );
    }

    #[test]
    fn a_symbolic_batch_is_accepted() {
        assert_eq!(checked("dynamic_batch.onnx").unwrap().contract, LEGACY);
    }

    #[test]
    fn a_width_of_60_names_both_accepted_widths() {
        let message = refused("bad_width.onnx");
        assert!(message.contains("observation width is 60"), "{message}");
        assert!(
            message.contains("expected 65 (mouth-v1) or 61 (legacy)"),
            "{message}"
        );
    }

    #[test]
    fn a_batch_of_two_is_refused() {
        assert!(refused("bad_batch.onnx").contains("batch is 2"));
    }

    #[test]
    fn a_dynamic_hidden_width_is_refused() {
        assert!(refused("dynamic_hidden.onnx").contains("hidden width is hidden"));
    }

    #[test]
    fn a_state_shape_mismatch_is_refused() {
        assert!(refused("bad_state_shape.onnx").contains("do not match"));
    }

    #[test]
    fn a_missing_state_tensor_is_refused() {
        assert!(refused("missing_state.onnx").contains("2 input(s) and 3 output(s)"));
    }

    #[test]
    fn an_extra_input_is_refused() {
        assert!(refused("extra_input.onnx").contains("4 input(s)"));
    }

    #[test]
    fn a_double_tensor_is_refused() {
        assert!(refused("wrong_type.onnx").contains("element type is double"));
    }

    #[test]
    fn a_rank_of_three_is_refused() {
        assert!(refused("bad_rank.onnx").contains("observation rank is 3"));
    }

    #[test]
    fn a_truncated_or_unknown_document_is_refused() {
        for bytes in [&b""[..], &b"\x3a\x05\x0a"[..]] {
            let error = onnx::parse(bytes).unwrap_err();
            assert_eq!(error.code(), ErrorCode::ModelInvalid);
        }
    }
}
