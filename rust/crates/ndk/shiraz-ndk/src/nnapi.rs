// SPDX-License-Identifier: GPL-3.0-only
//! CPU inference for the operations in Shiraz's neuralnetworks.h.
//!
//! Finishing a model or compilation consumes the builder. Executions borrow
//! output slices, so an out-of-bounds binding or dangling output is impossible.
//! File-backed memory is an explicit snapshot, never a hidden native mapping.
use std::{
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::Arc,
};

mod ops;
pub use ops::Op;

pub const FEATURE_LEVEL: i64 = 1_000_008;
const MAX_ELEMENTS: usize = 16 * 1024 * 1024;
const MAX_RANK: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    OutOfMemory = 1,
    BadData = 4,
    OpFailed = 5,
    BadState = 6,
    Unmappable = 7,
    OutputInsufficientSize = 8,
    UnavailableDevice = 9,
}
pub type Result<T> = std::result::Result<T, Error>;
use Error::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Cpu,
}
impl Device {
    pub const ALL: [Self; 1] = [Self::Cpu];
    pub fn name(self) -> &'static str {
        "shiraz-nnapi-cpu"
    }
    pub fn version(self) -> &'static str {
        "1.0.0"
    }
    pub fn feature_level(self) -> i64 {
        FEATURE_LEVEL
    }
    /// The local CPU runs synchronously and never queues pending device work.
    pub fn wait(self) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Memory(Vec<u8>);
impl Memory {
    /// Copy the buffer while holding its CPU read lease.
    pub fn from_hardware_buffer(buffer: &shiraz_window::buffer::HardwareBuffer) -> Result<Self> {
        let lock = buffer.read(None).map_err(|_| Unmappable)?;
        if lock.len() > MAX_ELEMENTS * 4 {
            return Err(BadData);
        }
        Self::from_bytes(lock.to_vec())
    }
    pub fn from_mapping(mapping: &crate::shared_memory::Mapping) -> Result<Self> {
        if mapping.size() > MAX_ELEMENTS * 4 {
            return Err(BadData);
        }
        let mut data = vec![0; mapping.size()];
        mapping.read(0, &mut data).map_err(|_| Unmappable)?;
        Self::from_bytes(data)
    }
    pub fn from_reader(reader: &mut (impl Read + Seek), offset: u64, size: usize) -> Result<Self> {
        if size == 0 || size > MAX_ELEMENTS * 4 {
            return Err(BadData);
        }
        let old = reader.stream_position().map_err(|_| Unmappable)?;
        let mut bytes = vec![0; size];
        let result = reader
            .seek(SeekFrom::Start(offset))
            .and_then(|_| reader.read_exact(&mut bytes));
        reader.seek(SeekFrom::Start(old)).map_err(|_| Unmappable)?;
        result.map_err(|_| Unmappable)?;
        Ok(Self(bytes))
    }
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_ELEMENTS * 4 {
            return Err(BadData);
        }
        Ok(Self(bytes))
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    F32,
    I32,
    U32,
    Bool,
    F16,
    Quant8,
    Quant16,
}
impl Kind {
    fn width(self) -> usize {
        match self {
            Self::Bool | Self::Quant8 => 1,
            Self::F16 | Self::Quant16 => 2,
            _ => 4,
        }
    }
}

fn elements(shape: &[usize]) -> Result<usize> {
    if shape.len() > MAX_RANK {
        return Err(BadData);
    }
    shape.iter().try_fold(1usize, |acc, &dim| {
        acc.checked_mul(dim)
            .filter(|n| (1..=MAX_ELEMENTS).contains(n))
            .ok_or(BadData)
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    kind: Kind,
    shape: Vec<usize>,
    data: Arc<[u8]>,
}
impl Tensor {
    pub fn from_bytes(kind: Kind, shape: &[usize], data: &[u8]) -> Result<Self> {
        if elements(shape)? * kind.width() != data.len() {
            return Err(BadData);
        }
        Ok(Self {
            kind,
            shape: shape.to_vec(),
            data: data.into(),
        })
    }
    pub fn floats(shape: &[usize], values: &[f32]) -> Result<Self> {
        if elements(shape)? != values.len() {
            return Err(BadData);
        }
        Ok(Self {
            kind: Kind::F32,
            shape: shape.to_vec(),
            data: values.iter().flat_map(|x| x.to_ne_bytes()).collect(),
        })
    }
    pub fn ints(shape: &[usize], values: &[i32]) -> Result<Self> {
        if elements(shape)? != values.len() {
            return Err(BadData);
        }
        Ok(Self {
            kind: Kind::I32,
            shape: shape.to_vec(),
            data: values.iter().flat_map(|x| x.to_ne_bytes()).collect(),
        })
    }
    pub fn shape(&self) -> &[usize] {
        &self.shape
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
    pub fn as_floats(&self) -> Result<Vec<f32>> {
        if self.kind != Kind::F32 {
            return Err(BadData);
        }
        Ok(self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_ne_bytes)
            .collect())
    }
    pub fn as_ints(&self) -> Result<Vec<i32>> {
        if self.kind != Kind::I32 {
            return Err(BadData);
        }
        Ok(self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(i32::from_ne_bytes)
            .collect())
    }
}

#[derive(Debug)]
struct Operand {
    // Computed at finish. Keep model outputs alive even after their last use.
    last_use: Option<usize>,
    kind: Kind,
    shape: Vec<usize>,
    value: Option<Tensor>,
}
impl Operand {
    fn check(&self, value: &Tensor) -> Result<()> {
        if self.kind != value.kind
            || self.shape.len() != value.shape.len()
            || self
                .shape
                .iter()
                .zip(&value.shape)
                .any(|(&n, &actual)| n != 0 && n != actual)
        {
            return Err(BadData);
        }
        Ok(())
    }
}

#[derive(Default, Debug)]
pub struct Model {
    operands: Vec<Operand>,
    steps: Vec<(Op, Vec<usize>, usize)>,
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    relax_fp16: bool,
}
impl Model {
    /// A zero dimension in the declaration is resolved at execution time.
    pub fn add_operand(&mut self, kind: Kind, shape: &[usize]) -> Result<usize> {
        if shape.len() > MAX_RANK || shape.iter().any(|&d| d > MAX_ELEMENTS) {
            return Err(BadData);
        }
        if !shape.contains(&0) {
            elements(shape)?;
        }
        let id = self.operands.len();
        self.operands.push(Operand {
            last_use: None,
            kind,
            shape: shape.to_vec(),
            value: None,
        });
        Ok(id)
    }
    pub fn set_operand_value(&mut self, id: usize, value: Tensor) -> Result<()> {
        let operand = self.operands.get_mut(id).ok_or(BadData)?;
        operand.check(&value)?;
        operand.value = Some(value);
        Ok(())
    }
    pub fn set_operand_bytes(&mut self, id: usize, bytes: &[u8]) -> Result<()> {
        let operand = self.operands.get(id).ok_or(BadData)?;
        self.set_operand_value(id, Tensor::from_bytes(operand.kind, &operand.shape, bytes)?)
    }
    pub fn add_operation(&mut self, op: Op, inputs: &[usize], output: usize) -> Result<()> {
        if inputs.is_empty()
            || output >= self.operands.len()
            || inputs.iter().any(|i| *i >= self.operands.len())
        {
            return Err(BadData);
        }
        self.steps.push((op, inputs.to_vec(), output));
        Ok(())
    }
    pub fn identify_inputs_and_outputs(
        &mut self,
        inputs: &[usize],
        outputs: &[usize],
    ) -> Result<()> {
        if outputs.is_empty()
            || inputs
                .iter()
                .chain(outputs)
                .any(|i| *i >= self.operands.len())
        {
            return Err(BadData);
        }
        self.inputs = inputs.to_vec();
        self.outputs = outputs.to_vec();
        Ok(())
    }
    /// CPU execution retains f32 precision even when lower precision is permitted.
    pub fn relax_fp16(&mut self, allow: bool) {
        self.relax_fp16 = allow;
    }
    pub fn supported_operations(&self, devices: &[Device]) -> Result<Vec<bool>> {
        if devices.is_empty() {
            return Err(UnavailableDevice);
        }
        Ok(self
            .steps
            .iter()
            .map(|(op, ids, out)| op.supports(ids, &self.operands, self.operands[*out].kind))
            .collect())
    }
    pub fn finish(mut self) -> Result<FinishedModel> {
        let mut defined: Vec<_> = self.operands.iter().map(|o| o.value.is_some()).collect();
        for &i in &self.inputs {
            if std::mem::replace(&mut defined[i], true) {
                return Err(BadData);
            }
        }
        for (step, (_, inputs, output)) in self.steps.iter().enumerate() {
            if defined[*output] || !inputs.iter().all(|i| defined[*i]) {
                return Err(BadData);
            }
            for &id in inputs.iter().chain([output]) {
                self.operands[id].last_use = Some(step);
            }
            defined[*output] = true;
        }
        if self.outputs.is_empty() || self.outputs.iter().any(|i| !defined[*i]) {
            return Err(BadState);
        }
        for &id in &self.outputs {
            self.operands[id].last_use = None;
        }
        Ok(FinishedModel(Arc::new(self)))
    }
}

#[derive(Debug, Clone)]
pub struct FinishedModel(Arc<Model>);

#[derive(Debug, Clone, Copy, Default)]
pub enum Preference {
    LowPower,
    #[default]
    FastSingleAnswer,
    SustainedSpeed,
}
#[derive(Debug, Clone, Copy, Default)]
pub enum Priority {
    Low,
    #[default]
    Medium,
    High,
}

#[derive(Debug)]
pub struct Compilation {
    model: FinishedModel,
    pub preference: Preference,
    pub priority: Priority,
    /// Optional cache hint. The CPU evaluator has no compiled binary to persist.
    pub cache: Option<(PathBuf, [u8; 32])>,
}
impl Compilation {
    pub fn new(model: FinishedModel) -> Self {
        Self {
            model,
            preference: Preference::default(),
            priority: Priority::default(),
            cache: None,
        }
    }
    pub fn for_devices(model: FinishedModel, devices: &[Device]) -> Result<Self> {
        if devices.is_empty() {
            return Err(UnavailableDevice);
        }
        Ok(Self::new(model))
    }
    pub fn finish(self) -> Result<Program> {
        if self
            .model
            .0
            .supported_operations(&Device::ALL)?
            .contains(&false)
        {
            return Err(OpFailed);
        }
        Ok(Program(Arc::new(self)))
    }
}

#[derive(Clone, Debug)]
pub struct Program(Arc<Compilation>);
pub struct Burst(Program);
pub struct Event(Result<()>);
impl Event {
    pub fn wait(self) -> Result<()> {
        self.0
    }
}

impl Program {
    fn model(&self) -> &Model {
        &self.0.model.0
    }
    pub fn burst(&self) -> Burst {
        Burst(self.clone())
    }
    pub fn execution<'a>(&self) -> Execution<'a> {
        Execution {
            program: self.clone(),
            inputs: vec![None; self.model().inputs.len()],
            buffers: (0..self.model().outputs.len()).map(|_| None).collect(),
            outputs: Vec::new(),
        }
    }
    pub fn run(&self, inputs: &[Tensor]) -> Result<Vec<Tensor>> {
        let mut e = self.execution();
        for (i, t) in inputs.iter().enumerate() {
            e.set_input(i, t.clone())?;
        }
        e.compute()?;
        Ok(e.outputs)
    }
}

pub struct Execution<'a> {
    program: Program,
    inputs: Vec<Option<Tensor>>,
    buffers: Vec<Option<&'a mut [u8]>>,
    outputs: Vec<Tensor>,
}
impl<'a> Execution<'a> {
    pub fn set_input(&mut self, index: usize, value: Tensor) -> Result<()> {
        let m = self.program.model();
        let id = *m.inputs.get(index).ok_or(BadData)?;
        m.operands[id].check(&value)?;
        self.inputs[index] = Some(value);
        self.outputs.clear();
        Ok(())
    }
    pub fn set_input_bytes(&mut self, index: usize, bytes: &[u8]) -> Result<()> {
        let m = self.program.model();
        let operand = &m.operands[*m.inputs.get(index).ok_or(BadData)?];
        self.set_input(
            index,
            Tensor::from_bytes(operand.kind, &operand.shape, bytes)?,
        )
    }
    pub fn set_output(&mut self, index: usize, buffer: &'a mut [u8]) -> Result<()> {
        *self.buffers.get_mut(index).ok_or(BadData)? = Some(buffer);
        Ok(())
    }
    pub fn output(&self, index: usize) -> Result<&Tensor> {
        self.outputs.get(index).ok_or(BadState)
    }
    pub fn compute(&mut self) -> Result<()> {
        self.outputs.clear();
        let model = self.program.model();
        let mut values: Vec<_> = model.operands.iter().map(|o| o.value.clone()).collect();
        for (&idx, t) in model.inputs.iter().zip(&self.inputs) {
            values[idx] = Some(t.clone().ok_or(BadData)?);
        }
        for (step, (op, ids, id)) in model.steps.iter().enumerate() {
            let inputs = ids
                .iter()
                .map(|i| values[*i].as_ref().ok_or(BadData))
                .collect::<Result<Vec<_>>>()?;
            let result = op.eval(
                &inputs,
                model.operands[*id].kind,
                &model.operands[*id].shape,
            )?;
            model.operands[*id].check(&result)?;
            values[*id] = Some(result);
            for &i in ids.iter().chain([id]) {
                if model.operands[i].last_use == Some(step) {
                    values[i] = None;
                }
            }
        }
        self.outputs = model
            .outputs
            .iter()
            .map(|i| values[*i].clone().ok_or(BadData))
            .collect::<Result<_>>()?;
        // Never partially overwrite a caller's buffers when a later output is too short.
        if self
            .buffers
            .iter()
            .zip(&self.outputs)
            .any(|(b, t)| b.as_ref().is_some_and(|s| s.len() < t.data.len()))
        {
            return Err(OutputInsufficientSize);
        }
        for (buf, t) in self.buffers.iter_mut().zip(&self.outputs) {
            if let Some(b) = buf {
                b[..t.data.len()].copy_from_slice(&t.data);
            }
        }
        Ok(())
    }
    pub fn start_compute(&mut self) -> Event {
        Event(self.compute())
    }
    pub fn burst_compute(&mut self, burst: &Burst) -> Result<()> {
        if !Arc::ptr_eq(&self.program.0, &burst.0.0) {
            return Err(BadState);
        }
        self.compute()
    }
}
