//! The slice of the ONNX protobuf a policy gate needs.
//!
//! ONNX is a protobuf whose schema is much larger than the studio needs. This
//! reads the graph's input and output names, element types and dimensions and
//! skips every other field by wire type. The gate is a preflight, not a
//! replacement for ONNX Runtime: `robotd` still opens the graph and warms it up
//! before a robot moves. Parsing here is pure, so it stays in L0.
//!
//! The field numbers come from `onnx.proto`: `ModelProto.graph = 7`,
//! `GraphProto.input = 11`, `GraphProto.output = 12`, `ValueInfoProto.name = 1`,
//! `ValueInfoProto.type = 2`, `TypeProto.tensor_type = 1`,
//! `Tensor.elem_type = 1`, `Tensor.shape = 2`, `TensorShapeProto.dim = 1`,
//! `Dimension.dim_value = 1`, `Dimension.dim_param = 2`.

use crate::{Error, ErrorCode, Result};

const MODEL_GRAPH: u32 = 7;
const GRAPH_INPUT: u32 = 11;
const GRAPH_OUTPUT: u32 = 12;
const VALUE_INFO_NAME: u32 = 1;
const VALUE_INFO_TYPE: u32 = 2;
const TYPE_TENSOR: u32 = 1;
const TENSOR_ELEMENT_TYPE: u32 = 1;
const TENSOR_SHAPE: u32 = 2;
const SHAPE_DIM: u32 = 1;
const DIM_VALUE: u32 = 1;
const DIM_PARAM: u32 = 2;

const WIRE_VARINT: u8 = 0;
const WIRE_64: u8 = 1;
const WIRE_LEN: u8 = 2;
const WIRE_32: u8 = 5;

/// The element type as declared in the model. Anything but `Float` is refused
/// by the policy gate; keeping the raw value makes the message say which one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElementType {
    Float,
    Double,
    Other(i32),
}

impl ElementType {
    fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Float,
            11 => Self::Double,
            other => Self::Other(other as i32),
        }
    }
}

impl std::fmt::Display for ElementType {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Float => formatter.write_str("float"),
            Self::Double => formatter.write_str("double"),
            Self::Other(value) => write!(formatter, "ONNX element type {value}"),
        }
    }
}

/// One dimension. A symbolic name is an exporter's dynamic dimension, and is
/// only accepted where the policy contract allows a dynamic batch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Dimension {
    Fixed(i64),
    Symbolic(String),
    Unknown,
}

impl std::fmt::Display for Dimension {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fixed(value) => write!(formatter, "{value}"),
            Self::Symbolic(name) => formatter.write_str(name),
            Self::Unknown => formatter.write_str("?"),
        }
    }
}

/// One graph input or output. `element` is `None` when the value is not a
/// tensor at all, which the policy gate refuses.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelTensor {
    pub name: String,
    pub element: Option<ElementType>,
    pub dimensions: Vec<Dimension>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OnnxModel {
    pub inputs: Vec<ModelTensor>,
    pub outputs: Vec<ModelTensor>,
}

/// Read the graph's inputs and outputs. Unknown fields are skipped, so a newer
/// exporter's metadata does not make an otherwise valid policy unreadable.
pub fn parse(bytes: &[u8]) -> Result<OnnxModel> {
    let mut reader = Reader::new(bytes);
    let mut graph = None;
    while !reader.done() {
        let (field, wire) = reader.key()?;
        if field == MODEL_GRAPH && wire == WIRE_LEN {
            if graph.is_some() {
                return Err(invalid("model has more than one graph"));
            }
            graph = Some(parse_graph(reader.delimited()?)?);
        } else {
            reader.skip(wire)?;
        }
    }
    graph.ok_or_else(|| invalid("model has no graph"))
}

fn parse_graph(bytes: &[u8]) -> Result<OnnxModel> {
    let mut model = OnnxModel::default();
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (GRAPH_INPUT, WIRE_LEN) => model.inputs.push(parse_value_info(reader.delimited()?)?),
            (GRAPH_OUTPUT, WIRE_LEN) => model.outputs.push(parse_value_info(reader.delimited()?)?),
            _ => reader.skip(wire)?,
        }
    }
    Ok(model)
}

fn parse_value_info(bytes: &[u8]) -> Result<ModelTensor> {
    let mut name = None;
    let mut element = None;
    let mut dimensions = Vec::new();
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (VALUE_INFO_NAME, WIRE_LEN) => name = Some(text(reader.delimited()?)?),
            (VALUE_INFO_TYPE, WIRE_LEN) => {
                (element, dimensions) = parse_type(reader.delimited()?)?;
            }
            _ => reader.skip(wire)?,
        }
    }
    let name = name.ok_or_else(|| invalid("model tensor has no name"))?;
    Ok(ModelTensor {
        name,
        element,
        dimensions,
    })
}

fn parse_type(bytes: &[u8]) -> Result<(Option<ElementType>, Vec<Dimension>)> {
    let mut reader = Reader::new(bytes);
    let mut tensor = None;
    while !reader.done() {
        let (field, wire) = reader.key()?;
        if field == TYPE_TENSOR && wire == WIRE_LEN {
            tensor = Some(parse_tensor_type(reader.delimited()?)?);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(tensor.unwrap_or((None, Vec::new())))
}

fn parse_tensor_type(bytes: &[u8]) -> Result<(Option<ElementType>, Vec<Dimension>)> {
    let mut element = None;
    let mut dimensions = Vec::new();
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (TENSOR_ELEMENT_TYPE, WIRE_VARINT) => {
                element = Some(ElementType::from_i64(reader.varint()? as i64));
            }
            (TENSOR_SHAPE, WIRE_LEN) => dimensions = parse_shape(reader.delimited()?)?,
            _ => reader.skip(wire)?,
        }
    }
    Ok((element, dimensions))
}

fn parse_shape(bytes: &[u8]) -> Result<Vec<Dimension>> {
    let mut dimensions = Vec::new();
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        let (field, wire) = reader.key()?;
        if field == SHAPE_DIM && wire == WIRE_LEN {
            dimensions.push(parse_dimension(reader.delimited()?)?);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(dimensions)
}

fn parse_dimension(bytes: &[u8]) -> Result<Dimension> {
    let mut dimension = Dimension::Unknown;
    let mut reader = Reader::new(bytes);
    while !reader.done() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (DIM_VALUE, WIRE_VARINT) => dimension = Dimension::Fixed(reader.varint()? as i64),
            (DIM_PARAM, WIRE_LEN) => dimension = Dimension::Symbolic(text(reader.delimited()?)?),
            _ => reader.skip(wire)?,
        }
    }
    Ok(dimension)
}

fn text(bytes: &[u8]) -> Result<String> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| invalid("model text is not UTF-8"))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::with_code(ErrorCode::ModelInvalid, message.into())
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn done(&self) -> bool {
        self.offset >= self.bytes.len()
    }

    fn varint(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..=63).step_by(7) {
            let byte = *self
                .bytes
                .get(self.offset)
                .ok_or_else(|| invalid("model ends inside a varint"))?;
            self.offset += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(invalid("model varint is too long"))
    }

    fn key(&mut self) -> Result<(u32, u8)> {
        let key = self.varint()?;
        let field =
            u32::try_from(key >> 3).map_err(|_| invalid("model field number is too large"))?;
        let wire = (key & 7) as u8;
        if field == 0 {
            return Err(invalid("model field number is zero"));
        }
        Ok((field, wire))
    }

    fn delimited(&mut self) -> Result<&'a [u8]> {
        let length = usize::try_from(self.varint()?)
            .map_err(|_| invalid("model field length is too large"))?;
        self.take(length)
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| invalid("model ends inside a field"))?;
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn skip(&mut self, wire: u8) -> Result<()> {
        match wire {
            WIRE_VARINT => self.varint().map(|_| ()),
            WIRE_64 => self.take(8).map(|_| ()),
            WIRE_LEN => self.delimited().map(|_| ()),
            WIRE_32 => self.take(4).map(|_| ()),
            other => Err(invalid(format!("model uses unsupported wire type {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_document_is_a_model_error() {
        let error = parse(&[]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ModelInvalid);
        assert!(error.to_string().contains("no graph"));
    }

    #[test]
    fn a_truncated_message_is_a_model_error_not_a_panic() {
        let error = parse(&[0x3a, 0x05, 0x0a]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ModelInvalid);
    }

    #[test]
    fn unknown_fields_are_skipped() {
        let mut model = Vec::new();
        field_varint(1, 8, &mut model);
        field_bytes(7, &graph(&[]), &mut model);
        field_bytes(14, b"metadata", &mut model);
        let parsed = parse(&model).unwrap();
        assert!(parsed.inputs.is_empty());
    }

    #[test]
    fn a_value_info_without_a_name_is_refused() {
        let mut value = Vec::new();
        field_bytes(2, &type_proto(1, &[1, 61]), &mut value);
        let error = parse(&model(&[value], &[])).unwrap_err();
        assert!(error.to_string().contains("no name"));
    }

    #[test]
    fn a_dynamic_dimension_keeps_its_symbolic_name() {
        let parsed = parse(&model(&[tensor("obs", 1, &[1, -1])], &[])).unwrap();
        assert_eq!(
            parsed.inputs[0].dimensions[1],
            Dimension::Symbolic("batch".to_owned())
        );
    }

    #[test]
    fn a_mouth_v1_graph_is_accepted_at_its_own_widths() {
        let bytes = model(
            &[tensor("obs", 1, &[1, 65])],
            &[tensor("actions", 1, &[-1, 15])],
        );
        let shape = crate::model::check(&parse(&bytes).unwrap()).unwrap();
        assert_eq!(shape.contract, crate::model::MOUTH_V1);
        assert!(!shape.recurrent);
    }

    #[test]
    fn a_mouth_v1_observation_with_legacy_actions_is_refused() {
        let bytes = model(
            &[tensor("obs", 1, &[1, 65])],
            &[tensor("actions", 1, &[1, 14])],
        );
        let error = crate::model::check(&parse(&bytes).unwrap()).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ModelInvalid);
        assert!(
            error
                .to_string()
                .contains("action width is 14, expected 15 (mouth-v1)"),
            "{error}"
        );
    }

    fn varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn field_varint(field: u32, value: u64, out: &mut Vec<u8>) {
        varint(u64::from(field) << 3, out);
        varint(value, out);
    }

    fn field_bytes(field: u32, body: &[u8], out: &mut Vec<u8>) {
        varint((u64::from(field) << 3) | u64::from(WIRE_LEN), out);
        varint(body.len() as u64, out);
        out.extend_from_slice(body);
    }

    fn tensor(name: &str, element: i64, dims: &[i64]) -> Vec<u8> {
        let mut value = Vec::new();
        field_bytes(VALUE_INFO_NAME, name.as_bytes(), &mut value);
        field_bytes(VALUE_INFO_TYPE, &type_proto(element, dims), &mut value);
        value
    }

    fn type_proto(element: i64, dims: &[i64]) -> Vec<u8> {
        let mut shape = Vec::new();
        for dim in dims {
            let mut body = Vec::new();
            if *dim < 0 {
                field_bytes(DIM_PARAM, b"batch", &mut body);
            } else {
                field_varint(DIM_VALUE, *dim as u64, &mut body);
            }
            field_bytes(SHAPE_DIM, &body, &mut shape);
        }
        let mut tensor_type = Vec::new();
        field_varint(TENSOR_ELEMENT_TYPE, element as u64, &mut tensor_type);
        field_bytes(TENSOR_SHAPE, &shape, &mut tensor_type);
        let mut proto = Vec::new();
        field_bytes(TYPE_TENSOR, &tensor_type, &mut proto);
        proto
    }

    fn graph(values: &[Vec<u8>]) -> Vec<u8> {
        let mut body = Vec::new();
        for value in values {
            field_bytes(GRAPH_INPUT, value, &mut body);
        }
        body
    }

    fn model(inputs: &[Vec<u8>], outputs: &[Vec<u8>]) -> Vec<u8> {
        let mut graph_body = Vec::new();
        for value in inputs {
            field_bytes(GRAPH_INPUT, value, &mut graph_body);
        }
        for value in outputs {
            field_bytes(GRAPH_OUTPUT, value, &mut graph_body);
        }
        let mut model_body = Vec::new();
        field_bytes(MODEL_GRAPH, &graph_body, &mut model_body);
        model_body
    }
}
