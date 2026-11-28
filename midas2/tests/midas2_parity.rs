//! Parity tests for `midas2` mirroring upstream `MIDAS2/tests/` plus gradient & MAR-1 checks.

use midas2::loss::{LossWeights, MixedLoss, masked_loss};
use midas2::nn::{Autoencoder, Linear};
use midas2::{
    Column, ColumnType, DataFrame, Dataset, FitOptions, Midas, MidasConfig, TransformOptions,
    combine, imp_mean,
};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

fn make_sample_mar_df(n: usize, seed: u64) -> DataFrame {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut x1 = Vec::with_capacity(n);
    let mut x2 = Vec::with_capacity(n);
    let mut x3 = Vec::with_capacity(n);
    let mut y = Vec::with_capacity(n);

    let randn = |rng: &mut StdRng| -> f64 {
        let u1: f64 = rng.random::<f64>().max(1e-12);
        let u2: f64 = rng.random::<f64>();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    };

    for _ in 0..n {
        let v1 = randn(&mut rng);
        let v2 = 0.3 * v1 + 0.95 * randn(&mut rng);
        let v3 = -0.2 * v1 + 0.98 * randn(&mut rng);
        let eps = randn(&mut rng);
        let target = 2.0 * v1 - 1.5 * v2 + 0.8 * v3 + 0.25 * eps;

        x1.push(Some(v1));
        x2.push(if rng.random::<f64>() < 0.15 {
            None
        } else {
            Some(v2)
        });
        x3.push(if rng.random::<f64>() < 0.15 {
            None
        } else {
            Some(v3)
        });
        // MAR missingness on y depending on v1
        let miss_prob = if v1 > 0.5 { 0.25 } else { 0.10 };
        y.push(if rng.random::<f64>() < miss_prob {
            None
        } else {
            Some(target)
        });
    }

    DataFrame::new(vec![
        ("y".to_owned(), Column::Numeric(y)),
        ("x1".to_owned(), Column::Numeric(x1)),
        ("x2".to_owned(), Column::Numeric(x2)),
        ("x3".to_owned(), Column::Numeric(x3)),
    ])
    .unwrap()
}

#[test]
fn omit_first_skips_column_in_forward() {
    let df = DataFrame::new(vec![
        (
            "y".to_owned(),
            Column::Numeric(vec![Some(0.0), Some(1.0), None, Some(0.0)]),
        ),
        (
            "x1".to_owned(),
            Column::Numeric(vec![Some(1.0), Some(2.0), Some(3.0), Some(4.0)]),
        ),
        (
            "x2".to_owned(),
            Column::Numeric(vec![Some(0.0), Some(1.0), None, Some(0.0)]),
        ),
    ])
    .unwrap();

    let mut mod_ = Midas::new(MidasConfig {
        hidden_layers: vec![4],
        dropout_prob: 0.5,
    });
    mod_.fit(
        &df,
        FitOptions {
            epochs: 0,
            batch_size: 2,
            omit_first: true,
            seed: Some(42),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(mod_.dataset.as_ref().unwrap().ncols, 3);
    assert_eq!(mod_.model.as_ref().unwrap().encoder_in_features(), 2);

    let out = mod_
        .transform(
            None,
            TransformOptions {
                m: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(out[0].column_names(), df.column_names());
}

#[test]
fn transform_preserves_observed_values() {
    let df = DataFrame::new(vec![
        (
            "num".to_owned(),
            Column::Numeric(vec![Some(1.0), None, Some(3.0), Some(4.0)]),
        ),
        (
            "bin".to_owned(),
            Column::Numeric(vec![Some(0.0), Some(1.0), None, Some(0.0)]),
        ),
        (
            "cat".to_owned(),
            Column::Categorical(vec![
                Some("r".to_owned()),
                Some("g".to_owned()),
                Some("b".to_owned()),
                None,
            ]),
        ),
    ])
    .unwrap();

    let mut mod_ = Midas::new(MidasConfig {
        hidden_layers: vec![8],
        dropout_prob: 0.5,
    });
    mod_.fit(
        &df,
        FitOptions {
            epochs: 0,
            batch_size: 2,
            seed: Some(7),
            ..Default::default()
        },
    )
    .unwrap();

    let imp = mod_
        .transform(
            None,
            TransformOptions {
                m: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap();

    assert_eq!(imp.missing_count(), 0);
    if let (Column::Numeric(orig), Column::Numeric(out)) =
        (df.column("num").unwrap(), imp.column("num").unwrap())
    {
        for (o, i) in orig.iter().zip(out.iter()) {
            if let Some(ov) = o {
                assert_eq!(i.unwrap(), *ov);
            }
        }
    }
    if let (Column::Categorical(orig), Column::Categorical(out)) =
        (df.column("cat").unwrap(), imp.column("cat").unwrap())
    {
        for (o, i) in orig.iter().zip(out.iter()) {
            if let Some(ov) = o {
                assert_eq!(i.as_deref().unwrap(), ov);
            }
        }
    }
}

#[test]
fn unseen_category_flagged_missing() {
    let train = DataFrame::new(vec![(
        "cat".to_owned(),
        Column::Categorical(vec![
            Some("a".to_owned()),
            Some("b".to_owned()),
            Some("c".to_owned()),
        ]),
    )])
    .unwrap();
    let ds_train = Dataset::from_dataframe(&train).unwrap();

    let test = DataFrame::new(vec![(
        "cat".to_owned(),
        Column::Categorical(vec![Some("d".to_owned())]),
    )])
    .unwrap();
    let ds_test = Dataset::from_dataframe_with_schema(&test, ds_train.schema, true).unwrap();

    assert!(!ds_test.mask_expand[0]);
    assert!(!ds_test.mask_expand[1]);
    assert!(!ds_test.mask_expand[2]);
}

#[test]
fn mixed_loss_shape_and_masked_match() {
    let col_types = vec![ColumnType::Num, ColumnType::Bin, ColumnType::Cat(3)];
    let pred = vec![2.0, 0.0, 0.2, -0.1, 0.0];
    let tgt = vec![1.0, 1.0, 0.0, 1.0, 0.0];
    let mask = vec![true, true, true, false, true];

    let loss_fn = MixedLoss::new(&col_types, LossWeights::default());
    let matrix = loss_fn.elementwise(&pred, &tgt, 1).unwrap();
    assert_eq!(matrix.len(), pred.len());
    assert!((matrix[2] - matrix[3]).abs() < 1e-6);
    assert!((matrix[3] - matrix[4]).abs() < 1e-6);

    let old = masked_loss(&matrix, &mask).unwrap();
    let (new_loss, _grad) = loss_fn.masked_loss_and_grad(&pred, &tgt, &mask, 1).unwrap();
    assert!((old - new_loss).abs() < 1e-6);
}

#[test]
fn masked_loss_guards_shape_and_empty_mask() {
    assert!(masked_loss(&[0.0; 6], &[true; 4]).is_err());
    assert!(masked_loss(&[1.0; 4], &[false; 4]).is_err());
}

#[test]
fn categorical_round_trip_and_logits_mode() {
    let df = DataFrame::new(vec![
        (
            "cat".to_owned(),
            Column::Categorical(vec![
                Some("a".to_owned()),
                Some("a".to_owned()),
                Some("b".to_owned()),
                Some("c".to_owned()),
            ]),
        ),
        (
            "x".to_owned(),
            Column::Numeric(vec![Some(0.0), Some(1.0), Some(2.0), Some(3.0)]),
        ),
    ])
    .unwrap();

    let mut mod_ = Midas::new(MidasConfig {
        hidden_layers: vec![8, 4],
        dropout_prob: 0.5,
    });
    mod_.fit(
        &df,
        FitOptions {
            epochs: 0,
            batch_size: 2,
            seed: Some(123),
            ..Default::default()
        },
    )
    .unwrap();

    let ds = mod_.dataset.as_ref().unwrap();
    assert_eq!(
        ds.schema.col_types,
        vec![ColumnType::Cat(3), ColumnType::Pos]
    );
    assert_eq!(ds.schema.col_names, vec!["cat_a", "cat_b", "cat_c", "x"]);

    let out_df = mod_
        .transform(
            None,
            TransformOptions {
                m: 1,
                revert_cols: true,
                format_x: false,
            },
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(out_df.column("cat"), df.column("cat"));

    let raw_df = mod_
        .transform(
            None,
            TransformOptions {
                m: 1,
                revert_cols: false,
                format_x: false,
            },
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(raw_df.ncols(), 4);
}

#[test]
fn transform_seed_behavior_and_mc_dropout_variation() {
    let df = DataFrame::new(vec![
        (
            "x".to_owned(),
            Column::Numeric(vec![Some(0.0), Some(1.0), None, Some(0.0), Some(2.5), None]),
        ),
        (
            "y".to_owned(),
            Column::Numeric(vec![
                Some(1.0),
                Some(2.0),
                Some(3.0),
                None,
                Some(5.0),
                Some(6.0),
            ]),
        ),
    ])
    .unwrap();

    let mut mod_ = Midas::new(MidasConfig {
        hidden_layers: vec![16],
        dropout_prob: 0.5,
    });
    mod_.fit(
        &df,
        FitOptions {
            epochs: 5,
            batch_size: 2,
            seed: Some(99),
            ..Default::default()
        },
    )
    .unwrap();

    let a1 = mod_
        .transform(
            None,
            TransformOptions {
                m: 3,
                ..Default::default()
            },
        )
        .unwrap();
    let a2 = mod_
        .transform(
            None,
            TransformOptions {
                m: 3,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(a1, a2);
    // MC Dropout keeps draws distinct
    assert_ne!(a1[0], a1[1]);
}

#[test]
fn finite_difference_gradient_check() {
    // Use dropout_prob = 0.0 so forward pass is deterministic for finite differences.
    let col_types = vec![
        ColumnType::Num,
        ColumnType::Pos,
        ColumnType::Bin,
        ColumnType::Cat(3),
    ];
    let mut rng = StdRng::seed_from_u64(42);
    let input_dim = 6;
    let mut ae = Autoencoder::new(input_dim, &[5, 3], 0.0, &col_types, false, &mut rng);
    let loss_fn = MixedLoss::new(&col_types, LossWeights::default());

    let x = vec![
        -0.5, 1.2, 1.0, 1.0, 0.0, 0.0, // row 0
        0.8, 0.4, 0.0, 0.0, 1.0, 0.0, // row 1
    ];
    let mask = vec![
        true, true, true, true, true, true, // row 0
        true, false, true, true, true, true, // row 1
    ];
    let rows = 2;

    // Manually compute analytical gradients by running train_step with a dummy capture via clone
    let (pred, cache_layers_count) = (ae.forward(&x, rows, &mut rng), ae.layers.len());
    let (base_loss, grad_out) = loss_fn
        .masked_loss_and_grad(&pred, &x, &mask, rows)
        .unwrap();
    assert!(base_loss.is_finite());

    // Run backprop on a test copy using a single-step SGD probe via lr=1.0, weight_decay=0.0?
    // Better: verify Autoencoder gradient directly by checking parameter change with tiny SGD or checking MixedLoss grad first.
    let eps = 1e-3f32;
    for idx in 0..pred.len() {
        let mut p_plus = pred.clone();
        p_plus[idx] += eps;
        let mut p_minus = pred.clone();
        p_minus[idx] -= eps;
        let (l_plus, _) = loss_fn
            .masked_loss_and_grad(&p_plus, &x, &mask, rows)
            .unwrap();
        let (l_minus, _) = loss_fn
            .masked_loss_and_grad(&p_minus, &x, &mask, rows)
            .unwrap();
        let num_grad = (l_plus - l_minus) / (2.0 * eps);
        let ana_grad = grad_out[idx];
        let denom = num_grad.abs().max(ana_grad.abs()).max(1e-4);
        assert!(
            (num_grad - ana_grad).abs() / denom < 5e-3,
            "MixedLoss grad mismatch at {idx}: num={num_grad}, ana={ana_grad}"
        );
    }

    // Check full Autoencoder parameter gradients against finite differences!
    let (_base_ae_loss, ae_gw, ae_gb) = ae
        .loss_and_param_gradients(&x, &x, &mask, rows, &loss_fn, &mut rng)
        .unwrap();
    let ae_eps = 1e-3f32;
    for layer_idx in 0..ae.layers.len() {
        for wi in 0..ae.layers[layer_idx].weight.len() {
            let mut ae_p = ae.clone();
            ae_p.layers[layer_idx].weight[wi] += ae_eps;
            let mut ae_m = ae.clone();
            ae_m.layers[layer_idx].weight[wi] -= ae_eps;
            let (lp, _, _) = ae_p
                .loss_and_param_gradients(&x, &x, &mask, rows, &loss_fn, &mut rng)
                .unwrap();
            let (lm, _, _) = ae_m
                .loss_and_param_gradients(&x, &x, &mask, rows, &loss_fn, &mut rng)
                .unwrap();
            let ng = (lp - lm) / (2.0 * ae_eps);
            let ag = ae_gw[layer_idx][wi];
            assert!(
                (ng - ag).abs() < 1e-3,
                "AE layer {layer_idx} weight {wi} grad mismatch: num={ng}, ana={ag}"
            );
        }
        for bi in 0..ae.layers[layer_idx].bias.len() {
            let mut ae_p = ae.clone();
            ae_p.layers[layer_idx].bias[bi] += ae_eps;
            let mut ae_m = ae.clone();
            ae_m.layers[layer_idx].bias[bi] -= ae_eps;
            let (lp, _, _) = ae_p
                .loss_and_param_gradients(&x, &x, &mask, rows, &loss_fn, &mut rng)
                .unwrap();
            let (lm, _, _) = ae_m
                .loss_and_param_gradients(&x, &x, &mask, rows, &loss_fn, &mut rng)
                .unwrap();
            let ng = (lp - lm) / (2.0 * ae_eps);
            let ag = ae_gb[layer_idx][bi];
            assert!(
                (ng - ag).abs() < 1e-3,
                "AE layer {layer_idx} bias {bi} grad mismatch: num={ng}, ana={ag}"
            );
        }
    }

    assert!(cache_layers_count == 4);
    let mut opt = midas2::nn::AdamW::new(&ae.layers, 0.01);
    let mut losses = Vec::new();
    for _ in 0..100 {
        let l = ae
            .train_step(&x, &x, &mask, rows, &loss_fn, &mut opt, &mut rng)
            .unwrap();
        losses.push(l);
    }
    assert!(
        losses.last().unwrap() < &(losses[0] * 0.75),
        "Loss failed to decrease significantly: start={}, end={}",
        losses[0],
        losses.last().unwrap()
    );

    // Also test Linear backward directly via finite differences
    let lin = Linear::new(3, 2, &mut rng);
    let lx = vec![0.4f32, -0.7, 1.1, -0.2, 0.5, 0.9];
    let l_out = lin.forward(&lx, 2);
    let go = vec![0.3f32, -0.8, 0.5, 0.2];
    let (gi, gw, gb) = lin.backward(&lx, &go, 2);
    assert_eq!(l_out.len(), 4);
    assert_eq!(gb.len(), 2);
    for wi in 0..lin.weight.len() {
        let mut lp = lin.clone();
        lp.weight[wi] += eps;
        let mut lm = lin.clone();
        lm.weight[wi] -= eps;
        let fp: f32 = lp.forward(&lx, 2).iter().zip(&go).map(|(a, b)| a * b).sum();
        let fm: f32 = lm.forward(&lx, 2).iter().zip(&go).map(|(a, b)| a * b).sum();
        let ng = (fp - fm) / (2.0 * eps);
        assert!(
            (ng - gw[wi]).abs() < 1e-3,
            "Linear weight grad mismatch at {wi}: num={ng}, ana={}",
            gw[wi]
        );
    }
    for xi in 0..lx.len() {
        let mut xp = lx.clone();
        xp[xi] += eps;
        let mut xm = lx.clone();
        xm[xi] -= eps;
        let fp: f32 = lin
            .forward(&xp, 2)
            .iter()
            .zip(&go)
            .map(|(a, b)| a * b)
            .sum();
        let fm: f32 = lin
            .forward(&xm, 2)
            .iter()
            .zip(&go)
            .map(|(a, b)| a * b)
            .sum();
        let ng = (fp - fm) / (2.0 * eps);
        assert!(
            (ng - gi[xi]).abs() < 1e-3,
            "Linear input grad mismatch at {xi}: num={ng}, ana={}",
            gi[xi]
        );
    }
}

#[test]
fn mar_simulation_and_rubin_combine() {
    let df = make_sample_mar_df(600, 1337);
    let mut mod_ = Midas::new(MidasConfig {
        hidden_layers: vec![64, 32],
        dropout_prob: 0.2,
    });
    let losses = mod_
        .fit(
            &df,
            FitOptions {
                epochs: 120,
                batch_size: 32,
                lr: 0.005,
                corrupt_rate: 0.8,
                seed: Some(42),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(losses.last().unwrap() < &losses[0]);

    let imps = mod_
        .transform(
            None,
            TransformOptions {
                m: 5,
                revert_cols: true,
                format_x: false,
            },
        )
        .unwrap();
    assert_eq!(imps.len(), 5);
    for imp in &imps {
        assert_eq!(imp.missing_count(), 0);
    }

    let combined = combine(&imps, "y", None, true, true).unwrap();
    assert_eq!(combined.len(), 4);
    // True model: y = 2.0*x1 - 1.5*x2 + 0.8*x3
    let est_x1 = combined.iter().find(|t| t.term == "x1").unwrap().estimate;
    let est_x2 = combined.iter().find(|t| t.term == "x2").unwrap().estimate;
    let est_x3 = combined.iter().find(|t| t.term == "x3").unwrap().estimate;
    assert!(est_x1 > 1.2 && est_x1 < 2.6, "x1 est={est_x1}");
    assert!(est_x2 < -0.8 && est_x2 > -2.1, "x2 est={est_x2}");
    assert!(est_x3 > 0.3 && est_x3 < 1.3, "x3 est={est_x3}");

    let mean_vec = imp_mean(&[vec![1.0, 3.0], vec![3.0, 5.0]]).unwrap();
    assert_eq!(mean_vec, vec![2.0, 4.0]);
}

#[test]
fn mask_indicators_and_block_corrupt_eliminate_block_shrinkage() {
    let mut rng = StdRng::seed_from_u64(9001);
    let n = 400usize;
    let mut x1 = Vec::with_capacity(n);
    let mut x2 = Vec::with_capacity(n);
    let mut y_cols = vec![Vec::with_capacity(n); 5];

    for i in 0..n {
        let v1 = (rng.random::<f64>() - 0.5) * 4.0;
        let v2 = 0.8 * v1 + (rng.random::<f64>() - 0.5) * 0.6;
        x1.push(Some(v1));
        x2.push(Some(v2));

        // On the last 40 rows, make x1, x2 large (+2.5) and mask ALL y1..y5 (block missing).
        let is_test = i >= n - 40;
        if is_test {
            x1[i] = Some(2.5);
            x2[i] = Some(2.2);
            for col in &mut y_cols {
                col.push(None);
            }
        } else {
            for (k, col) in y_cols.iter_mut().enumerate() {
                let scale = 1.0 + 0.15 * (k as f64);
                col.push(Some(scale * v1 + 0.3 * v2));
            }
        }
    }

    let mut cols = vec![
        ("x1".to_owned(), Column::Numeric(x1)),
        ("x2".to_owned(), Column::Numeric(x2)),
    ];
    for (k, y) in y_cols.into_iter().enumerate() {
        cols.push((format!("y{k}"), Column::Numeric(y)));
    }
    let df = DataFrame::new(cols).unwrap();

    let mut model = Midas::new(MidasConfig {
        hidden_layers: vec![64, 32],
        dropout_prob: 0.2,
    });
    model
        .fit(
            &df,
            FitOptions {
                epochs: 120,
                batch_size: 32,
                lr: 0.003,
                corrupt_rate: 0.85,
                input_mask_indicators: true,
                block_corrupt: Some((vec![2, 3, 4, 5, 6], 0.5)),
                seed: Some(77),
                ..Default::default()
            },
        )
        .unwrap();

    let imps = model
        .transform(
            None,
            TransformOptions {
                m: 5,
                revert_cols: true,
                format_x: false,
            },
        )
        .unwrap();

    // True y0 for (x1=2.5, x2=2.2) is 2.5 + 0.3*2.2 = 3.16.
    // Without block_corrupt + mask indicators, block missingness shrinks toward 0.0.
    let mut sum_y0 = 0.0f64;
    for imp in &imps {
        if let Column::Numeric(vals) = imp.column("y0").unwrap() {
            for v in vals.iter().skip(n - 40) {
                sum_y0 += v.unwrap();
            }
        }
    }
    let mean_y0 = sum_y0 / (40.0 * 5.0);
    assert!(
        mean_y0 > 2.4 && mean_y0 < 3.8,
        "Expected unshrunk block-imputed y0 ~3.16, got {mean_y0}"
    );
}

#[test]
fn serialized_model_matches_in_memory_transform() {
    let df = DataFrame::new(vec![
        (
            "cat".to_owned(),
            Column::Categorical(vec![
                Some("a".to_owned()),
                Some("b".to_owned()),
                Some("c".to_owned()),
                Some("a".to_owned()),
            ]),
        ),
        (
            "x".to_owned(),
            Column::Numeric(vec![Some(1.0), Some(2.0), Some(3.0), None]),
        ),
        (
            "y".to_owned(),
            Column::Numeric(vec![Some(2.0), None, Some(6.0), Some(8.0)]),
        ),
    ])
    .unwrap();

    let mut model = Midas::new(MidasConfig {
        hidden_layers: vec![16, 8],
        dropout_prob: 0.25,
    });
    model
        .fit(
            &df,
            FitOptions {
                epochs: 20,
                batch_size: 2,
                input_mask_indicators: true,
                seed: Some(42),
                ..Default::default()
            },
        )
        .unwrap();

    let test_df = DataFrame::new(vec![
        (
            "cat".to_owned(),
            Column::Categorical(vec![Some("b".to_owned()), Some("unseen".to_owned())]),
        ),
        ("x".to_owned(), Column::Numeric(vec![Some(5.0), None])),
        ("y".to_owned(), Column::Numeric(vec![None, Some(4.0)])),
    ])
    .unwrap();

    let json = serde_json::to_string(&model).unwrap();
    let restored: Midas = serde_json::from_str(&json).unwrap();
    assert!(restored.dataset.is_none());

    let opts = TransformOptions {
        m: 5,
        revert_cols: true,
        format_x: true,
    };
    let in_mem = model.transform(Some(&test_df), opts).unwrap();
    let from_disk = restored.transform(Some(&test_df), opts).unwrap();
    assert_eq!(in_mem, from_disk);
}
