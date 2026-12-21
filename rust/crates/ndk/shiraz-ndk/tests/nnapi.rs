// SPDX-License-Identifier: GPL-3.0-only
use shiraz_ndk::nnapi::*;
use std::io::{Cursor, Seek, SeekFrom};

#[test]
fn original_fully_connected_softmax_graph() -> Result<()> {
    let [device] = Device::ALL;
    assert_eq!(device.name(), "shiraz-nnapi-cpu");
    assert_eq!(device.version(), "1.0.0");
    assert_eq!(device.feature_level(), 1_000_008);
    device.wait()?;
    let mut m = Model::default();
    let x = m.add_operand(Kind::F32, &[0, 2])?;
    let w = m.add_operand(Kind::F32, &[2, 2])?;
    let b = m.add_operand(Kind::F32, &[2])?;
    let act = m.add_operand(Kind::I32, &[])?;
    let fc = m.add_operand(Kind::F32, &[0, 2])?;
    let beta = m.add_operand(Kind::F32, &[])?;
    let y = m.add_operand(Kind::F32, &[0, 2])?;
    m.set_operand_value(w, Tensor::floats(&[2, 2], &[1., 0., 0., 2.])?)?;
    m.set_operand_bytes(b, &[0; 8])?;
    m.set_operand_value(act, Tensor::ints(&[], &[0])?)?;
    m.set_operand_value(beta, Tensor::floats(&[], &[1.])?)?;
    m.add_operation(Op::FullyConnected, &[x, w, b, act], fc)?;
    m.add_operation(Op::Softmax, &[fc, beta], y)?;
    m.relax_fp16(true);
    m.identify_inputs_and_outputs(&[x], &[y])?;
    assert_eq!(m.supported_operations(&[device])?, [true, true]);
    let model = m.finish()?;
    let mut compilation = Compilation::for_devices(model.clone(), &[device])?;
    compilation.preference = Preference::FastSingleAnswer;
    compilation.priority = Priority::High;
    compilation.cache = Some(("cache".into(), [7; 32]));
    let program = compilation.finish()?;
    let mut out = Memory::from_bytes(vec![0; 8])?;
    let mut e = program.execution();
    assert_eq!(e.compute(), Err(Error::BadData));
    e.set_input(0, Tensor::floats(&[1, 2], &[1., 1.])?)?;
    e.set_output(0, out.bytes_mut())?;
    e.start_compute().wait()?;
    let output = e.output(0)?;
    assert_eq!(output.shape(), [1, 2]);
    let v = output.as_floats()?;
    assert!((v[0] - 0.2689414).abs() < 1e-6 && (v[1] - 0.7310586).abs() < 1e-6);
    e.burst_compute(&program.burst())?;
    let other = Compilation::new(model).finish()?;
    assert_eq!(e.burst_compute(&other.burst()), Err(Error::BadState));
    drop(e);
    assert_eq!(out.bytes(), Tensor::floats(&[1, 2], &v)?.bytes());
    let mut tiny = [1; 7];
    let mut e = program.execution();
    e.set_input(0, Tensor::floats(&[1, 2], &[1., 1.])?)?;
    e.set_output(0, &mut tiny)?;
    assert_eq!(e.compute(), Err(Error::OutputInsufficientSize));
    assert_eq!(e.output(0)?.shape(), [1, 2]);
    drop(e);
    assert_eq!(tiny, [1; 7]);
    Ok(())
}

fn evaluate(op: Op, inputs: &[Tensor], kind: Kind, shape: &[usize]) -> Result<Tensor> {
    let mut m = Model::default();
    let ids = inputs
        .iter()
        .map(|t| m.add_operand(t.kind(), t.shape()))
        .collect::<Result<Vec<_>>>()?;
    let out = m.add_operand(kind, shape)?;
    m.add_operation(op, &ids, out)?;
    m.identify_inputs_and_outputs(&ids, &[out])?;
    Ok(Compilation::new(m.finish()?)
        .finish()?
        .run(inputs)?
        .remove(0))
}

#[test]
fn broadcast_fused_and_unary_ops() -> Result<()> {
    let l = Tensor::floats(&[2, 1], &[2., 4.])?;
    let r = Tensor::floats(&[1, 2], &[1., 2.])?;
    let data = [l, r];
    for (op, values) in [
        (Op::Add, [3., 4., 5., 6.]),
        (Op::Sub, [1., 0., 3., 2.]),
        (Op::Mul, [2., 4., 4., 8.]),
        (Op::Div, [2., 1., 4., 2.]),
    ] {
        assert_eq!(
            evaluate(op, &data, Kind::F32, &[2, 2])?.as_floats()?,
            values
        );
    }
    let [l, r] = data;
    assert_eq!(
        evaluate(
            Op::Mul,
            &[l, r, Tensor::ints(&[], &[3])?],
            Kind::F32,
            &[2, 2]
        )?
        .as_floats()?,
        [2., 4., 4., 6.]
    );
    let values = [Tensor::floats(&[3], &[-2., 0., 8.])?];
    for (op, v) in [
        (Op::Relu, [0., 0., 8.]),
        (Op::Relu1, [-1., 0., 1.]),
        (Op::Relu6, [0., 0., 6.]),
    ] {
        assert_eq!(evaluate(op, &values, Kind::F32, &[3])?.as_floats()?, v);
    }
    assert_eq!(
        evaluate(Op::Logistic, &values, Kind::F32, &[3])?.as_floats()?[1],
        0.5
    );
    assert_eq!(
        evaluate(Op::Tanh, &values, Kind::F32, &[3])?.as_floats()?[1],
        0.0
    );
    Ok(())
}

#[test]
fn shape_changing_ops_and_nontrivial_axes() -> Result<()> {
    let a = Tensor::floats(&[2, 3], &[2., 3., 1., 5., 3., 6.])?;
    let dim = Tensor::ints(&[], &[-1])?;
    let row = [a.clone(), dim.clone()];
    assert_eq!(
        evaluate(Op::Mean, &row, Kind::F32, &[2])?.as_floats()?,
        [2., 14. / 3.]
    );
    assert_eq!(
        evaluate(Op::ArgMin, &row, Kind::I32, &[2])?.as_ints()?,
        [2, 1]
    );
    assert_eq!(
        evaluate(Op::ArgMax, &row, Kind::I32, &[2])?.as_ints()?,
        [1, 2]
    );
    let t = evaluate(Op::Transpose, std::slice::from_ref(&a), Kind::F32, &[3, 2])?;
    assert_eq!(t.as_floats()?, [2., 5., 3., 3., 1., 6.]);
    let reshaped = evaluate(
        Op::Reshape,
        &[a.clone(), Tensor::ints(&[2], &[3, -1])?],
        Kind::F32,
        &[3, 2],
    )?;
    assert_eq!(reshaped.bytes(), a.bytes());
    let cat = evaluate(Op::Concat, &[a.clone(), a.clone(), dim], Kind::F32, &[2, 6])?;
    assert_eq!(
        cat.as_floats()?,
        [2., 3., 1., 2., 3., 1., 5., 3., 6., 5., 3., 6.]
    );
    let ints = evaluate(Op::Cast, std::slice::from_ref(&a), Kind::I32, &[2, 3])?;
    assert_eq!(evaluate(Op::Cast, &[ints], Kind::F32, &[2, 3])?, a);
    Ok(())
}

#[test]
fn invalid_inputs_and_memory_limits() -> Result<()> {
    let mut c = Cursor::new(vec![9, 8, 7, 6, 5]);
    c.seek(SeekFrom::Start(4)).unwrap();
    let mem = Memory::from_reader(&mut c, 1, 3)?;
    assert_eq!(mem.bytes(), [8, 7, 6]);
    assert_eq!(c.position(), 4);
    assert!(matches!(
        Memory::from_reader(&mut c, 2, 4),
        Err(Error::Unmappable)
    ));
    assert_eq!(c.position(), 4);
    assert!(Tensor::floats(&[usize::MAX, 2], &[]).is_err());
    let mut m = Model::default();
    assert!(m.add_operation(Op::Add, &[0, 1], 2).is_err());
    let x = m.add_operand(Kind::F32, &[2])?;
    assert!(m.set_operand_bytes(x, &[0; 4]).is_err());
    m.identify_inputs_and_outputs(&[], &[x])?;
    assert!(m.finish().is_err());
    let a = Tensor::floats(&[2, 2], &[0.; 4])?;
    for (op, arg) in [
        (Op::Transpose, vec![0, 0]),
        (Op::Reshape, vec![-1, -1]),
        (Op::ArgMax, vec![2]),
    ] {
        assert!(
            evaluate(
                op,
                &[a.clone(), Tensor::ints(&[arg.len()], &arg)?],
                Kind::F32,
                &[2, 2]
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn shared_intermediates_multiple_outputs_and_reexecution() -> Result<()> {
    let mut m = Model::default();
    let x = m.add_operand(Kind::F32, &[2])?;
    let square = m.add_operand(Kind::F32, &[2])?;
    let sum = m.add_operand(Kind::F32, &[2])?;
    let diff = m.add_operand(Kind::F32, &[2])?;
    m.add_operation(Op::Mul, &[x, x], square)?;
    m.add_operation(Op::Add, &[square, x], sum)?;
    m.add_operation(Op::Sub, &[sum, square], diff)?;
    m.identify_inputs_and_outputs(&[x], &[sum, diff])?;
    let program = Compilation::new(m.finish()?).finish()?;
    let mut e = program.execution();
    let mut a = [9u8; 8];
    let mut b = [8u8; 4];
    e.set_output(0, &mut a)?;
    e.set_output(1, &mut b)?;
    let input = Tensor::floats(&[2], &[-1., 3.])?;
    e.set_input_bytes(0, input.bytes())?;
    assert_eq!(e.compute(), Err(Error::OutputInsufficientSize));
    assert_eq!(e.output(0)?.as_floats()?, [0., 12.]);
    assert_eq!(e.output(1)?, &input);
    drop(e);
    assert_eq!(a, [9; 8]);
    assert_eq!(b, [8; 4]);
    let mut e = program.execution();
    assert_eq!(e.set_input_bytes(1, input.bytes()), Err(Error::BadData));
    for n in 1..10 {
        let v = n as f32;
        let t = Tensor::floats(&[2], &[v, -v])?;
        e.set_input(0, t.clone())?;
        assert_eq!(e.output(1), Err(Error::BadState));
        e.compute()?;
        assert_eq!(e.output(0)?.as_floats()?, [v * v + v, v * v - v]);
        assert_eq!(e.output(1)?, &t);
    }
    Ok(())
}

#[test]
fn support_query_checks_secondary_operands_and_arity() -> Result<()> {
    let mut m = Model::default();
    let x = m.add_operand(Kind::F32, &[2])?;
    let i = m.add_operand(Kind::I32, &[2])?;
    let y = m.add_operand(Kind::F32, &[2])?;
    assert_eq!(m.supported_operations(&[]), Err(Error::UnavailableDevice));
    m.add_operation(Op::Add, &[x, i], y)?;
    m.identify_inputs_and_outputs(&[x, i], &[y])?;
    assert_eq!(m.supported_operations(&Device::ALL)?, [false]);
    let model = m.finish()?;
    assert_eq!(
        Compilation::for_devices(model.clone(), &[]).unwrap_err(),
        Error::UnavailableDevice
    );
    assert_eq!(
        Compilation::new(model).finish().unwrap_err(),
        Error::OpFailed
    );
    let mut m = Model::default();
    let x = m.add_operand(Kind::F32, &[2])?;
    let y = m.add_operand(Kind::F32, &[2])?;
    for op in [Op::Add, Op::FullyConnected, Op::Concat] {
        m.add_operation(op, &[x], y)?;
    }
    assert_eq!(m.supported_operations(&Device::ALL)?, [false; 3]);
    m.identify_inputs_and_outputs(&[x], &[y])?;
    assert_eq!(m.finish().unwrap_err(), Error::BadData);
    Ok(())
}

#[test]
fn axis_softmax_multi_axis_mean_and_fused_activations() -> Result<()> {
    let a = Tensor::floats(&[2, 2], &[1., 2., 3., 4.])?;
    let beta = Tensor::floats(&[], &[1.])?;
    let inputs = [a.clone(), beta.clone(), Tensor::ints(&[], &[0])?];
    let result = evaluate(Op::Softmax, &inputs, Kind::F32, &[2, 2])?.as_floats()?;
    for (got, want) in result
        .iter()
        .zip([0.11920292, 0.11920292, 0.880797, 0.880797])
    {
        assert!((got - want).abs() < 1e-6);
    }
    assert_eq!(
        evaluate(Op::Softmax, std::slice::from_ref(&beta), Kind::F32, &[])?,
        beta
    );
    let keep = [
        a.clone(),
        Tensor::ints(&[2], &[-1, 0])?,
        Tensor::ints(&[], &[1])?,
    ];
    assert_eq!(
        evaluate(Op::Mean, &keep, Kind::F32, &[1, 1])?.as_floats()?,
        [2.5]
    );
    assert_eq!(
        evaluate(Op::ArgMax, std::slice::from_ref(&a), Kind::I32, &[])?.as_ints()?,
        [3]
    );
    let scalar = Tensor::floats(&[], &[2.5])?;
    for (act, expected) in [(1, [0., 0., 0.5, 1.5]), (2, [-1., -0.5, 0.5, 1.])] {
        let args = [a.clone(), scalar.clone(), Tensor::ints(&[], &[act])?];
        assert_eq!(
            evaluate(Op::Sub, &args, Kind::F32, &[2, 2])?.as_floats()?,
            expected
        );
    }
    Ok(())
}

#[test]
fn raw_types_keep_bytes_through_reshape_and_transpose() -> Result<()> {
    for (kind, width) in [
        (Kind::Bool, 1),
        (Kind::Quant8, 1),
        (Kind::Quant16, 2),
        (Kind::F16, 2),
        (Kind::U32, 4),
    ] {
        let bytes: Vec<_> = (0..6u8)
            .flat_map(|i| std::iter::repeat_n(i, width))
            .collect();
        let data = Tensor::from_bytes(kind, &[2, 3], &bytes)?;
        let t = evaluate(Op::Transpose, std::slice::from_ref(&data), kind, &[3, 2])?;
        assert_eq!(
            t.bytes()
                .chunks_exact(width)
                .map(|p| p[0])
                .collect::<Vec<_>>(),
            [0, 3, 1, 4, 2, 5]
        );
        assert_eq!(
            evaluate(Op::Cast, std::slice::from_ref(&data), kind, &[2, 3])?,
            data
        );
        assert_eq!(evaluate(Op::Reshape, &[data], kind, &[6])?.bytes(), bytes);
    }
    Ok(())
}

#[test]
fn rejects_bad_operands_before_computing() -> Result<()> {
    assert_eq!(Memory::from_bytes(vec![]).unwrap_err(), Error::BadData);
    assert_eq!(
        Memory::from_reader(&mut Cursor::new([2]), 0, usize::MAX).unwrap_err(),
        Error::BadData
    );
    assert_eq!(Tensor::floats(&[2], &[0.]), Err(Error::BadData));
    assert_eq!(Tensor::ints(&[1; 33], &[1]), Err(Error::BadData));
    assert_eq!(Tensor::ints(&[2], &[1]), Err(Error::BadData));
    let a = Tensor::floats(&[2, 2], &[1., 2., 3., 4.])?;
    let b = Tensor::floats(&[3], &[0.; 3])?;
    let k = Tensor::ints(&[], &[1])?;
    assert_eq!(a.as_ints(), Err(Error::BadData));
    assert_eq!(k.as_floats(), Err(Error::BadData));
    let mut m = Model::default();
    assert_eq!(m.add_operand(Kind::F32, &[usize::MAX]), Err(Error::BadData));
    let x = m.add_operand(Kind::F32, &[2, 2])?;
    assert_eq!(m.set_operand_value(x, b.clone()), Err(Error::BadData));
    assert_eq!(m.identify_inputs_and_outputs(&[], &[]), Err(Error::BadData));
    m.identify_inputs_and_outputs(&[x, x], &[x])?;
    assert_eq!(m.finish().unwrap_err(), Error::BadData);
    for (op, inputs) in [
        (Op::Add, vec![a.clone(), b.clone()]),
        (
            Op::Sub,
            vec![a.clone(), a.clone(), Tensor::ints(&[], &[8])?],
        ),
        (
            Op::Div,
            vec![a.clone(), a.clone(), Tensor::ints(&[2], &[1, 2])?],
        ),
        (Op::Concat, vec![a.clone(), b.clone(), k.clone()]),
        (Op::Mean, vec![a.clone(), Tensor::ints(&[], &[-3])?]),
        (Op::Reshape, vec![a.clone(), Tensor::ints(&[2], &[3, -1])?]),
        (Op::Reshape, vec![a.clone(), Tensor::ints(&[33], &[1; 33])?]),
        (Op::Softmax, vec![a.clone(), b.clone()]),
        (Op::Softmax, vec![a.clone(), Tensor::floats(&[], &[0.])?]),
        (
            Op::FullyConnected,
            vec![a.clone(), b.clone(), b.clone(), k.clone()],
        ),
        (Op::FullyConnected, vec![a.clone(), a.clone(), b, k]),
    ] {
        assert_eq!(
            evaluate(op, &inputs, Kind::F32, &[2, 2]),
            Err(Error::BadData),
            "{op:?}"
        );
    }
    let indices = Tensor::ints(&[2], &[0, 1])?;
    assert_eq!(
        evaluate(Op::ArgMin, &[a, indices], Kind::I32, &[2]),
        Err(Error::BadData)
    );
    Ok(())
}
