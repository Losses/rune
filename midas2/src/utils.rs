//! Multiple imputation pooling utilities (Rubin's combination rules, `MIDAS2/utils.py`).

use std::f64::consts::PI;

use anyhow::{Result, bail};

use crate::processing::{Column, DataFrame};

/// Combined regression estimate for one model term after Rubin's pooling rules.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedTerm {
    pub term: String,
    pub estimate: f64,
    pub std_error: f64,
    pub statistic: f64,
    pub df: f64,
    pub p_value: f64,
}

/// Elementwise mean across `m` numeric imputation matrices.
pub fn imp_mean(imputations: &[Vec<f64>]) -> Result<Vec<f64>> {
    if imputations.is_empty() {
        bail!("Cannot compute imp_mean of zero imputations.");
    }
    let len = imputations[0].len();
    let mut acc = vec![0.0f64; len];
    for imp in imputations {
        if imp.len() != len {
            bail!("Imputation length mismatch in imp_mean.");
        }
        for (a, &v) in acc.iter_mut().zip(imp.iter()) {
            *a += v;
        }
    }
    let m = imputations.len() as f64;
    for a in &mut acc {
        *a /= m;
    }
    Ok(acc)
}

/// Runs Gaussian OLS on each completed [`DataFrame`] and combines parameters via Rubin's rules.
pub fn combine(
    dfs: &[DataFrame],
    y: &str,
    ind_vars: Option<&[String]>,
    dof_adjust: bool,
    incl_constant: bool,
) -> Result<Vec<CombinedTerm>> {
    let m_count = dfs.len();
    if m_count < 2 {
        bail!("At least two datasets are required for combining results.");
    }

    let first_cols = dfs[0].column_names();
    let resolved_ind_vars: Vec<String> = match ind_vars {
        Some(vars) => vars.to_vec(),
        None => first_cols
            .into_iter()
            .filter(|&c| c != y)
            .map(ToOwned::to_owned)
            .collect(),
    };

    let mut term_names = Vec::new();
    if incl_constant {
        term_names.push("const".to_owned());
    }
    term_names.extend(resolved_ind_vars.iter().cloned());
    let p = term_names.len();

    let mut mods_est: Vec<Vec<f64>> = Vec::with_capacity(m_count);
    let mut mods_var: Vec<Vec<f64>> = Vec::with_capacity(m_count);
    let mut df_resid = 0.0f64;

    for (idx, df) in dfs.iter().enumerate() {
        let fit = fit_ols(df, y, &resolved_ind_vars, incl_constant)?;
        if idx == 0 {
            df_resid = fit.df_resid;
        }
        mods_est.push(fit.params);
        mods_var.push(fit.diag_cov);
    }

    let m = m_count as f64;
    let mut q_bar = vec![0.0f64; p];
    let mut u_bar = vec![0.0f64; p];
    for j in 0..p {
        for i in 0..m_count {
            q_bar[j] += mods_est[i][j];
            u_bar[j] += mods_var[i][j];
        }
        q_bar[j] /= m;
        u_bar[j] /= m;
    }

    let mut b_var = vec![0.0f64; p];
    for j in 0..p {
        let mut ss = 0.0f64;
        for est in &mods_est {
            let d = est[j] - q_bar[j];
            ss += d * d;
        }
        b_var[j] = ss / (m - 1.0);
    }

    let mut out = Vec::with_capacity(p);
    for j in 0..p {
        let q_var = u_bar[j] + (1.0 + 1.0 / m) * b_var[j];
        let std_error = if q_var > 0.0 { q_var.sqrt() } else { 0.0 };
        if q_var <= 0.0 || !q_var.is_finite() || std_error <= 0.0 || !std_error.is_finite() {
            let dof = if dof_adjust && df_resid > 0.0 {
                ((df_resid + 1.0) / (df_resid + 3.0)) * df_resid
            } else {
                0.0
            };
            out.push(CombinedTerm {
                term: term_names[j].clone(),
                estimate: q_bar[j],
                std_error: 0.0,
                statistic: 0.0,
                df: dof,
                p_value: 1.0,
            });
            continue;
        }
        let statistic = q_bar[j] / std_error;

        let v_m = if b_var[j] == 0.0 {
            f64::INFINITY
        } else {
            let ratio = u_bar[j] / ((1.0 + 1.0 / m) * b_var[j]);
            (m - 1.0) * (1.0 + ratio).powi(2)
        };

        let dof = if dof_adjust {
            let gamma = ((1.0 + 1.0 / m) * b_var[j]) / q_var;
            let v_obs = ((df_resid + 1.0) / (df_resid + 3.0)) * df_resid * (1.0 - gamma);
            1.0 / ((1.0 / v_m) + (1.0 / v_obs))
        } else {
            v_m
        };

        let p_value = two_sided_t_pvalue(statistic.abs(), dof);
        out.push(CombinedTerm {
            term: term_names[j].clone(),
            estimate: q_bar[j],
            std_error,
            statistic,
            df: dof,
            p_value,
        });
    }

    Ok(out)
}

struct OlsResult {
    params: Vec<f64>,
    diag_cov: Vec<f64>,
    df_resid: f64,
}

fn extract_numeric(df: &DataFrame, name: &str) -> Result<Vec<f64>> {
    let col = df
        .column(name)
        .ok_or_else(|| anyhow::anyhow!("Column '{name}' not found in DataFrame."))?;
    match col {
        Column::Numeric(vals) => vals
            .iter()
            .enumerate()
            .map(|(i, v)| v.ok_or_else(|| anyhow::anyhow!("Missing value at row {i} in '{name}'.")))
            .collect(),
        Column::Boolean(vals) => vals
            .iter()
            .enumerate()
            .map(|(i, v)| {
                v.map(|b| if b { 1.0 } else { 0.0 })
                    .ok_or_else(|| anyhow::anyhow!("Missing value at row {i} in '{name}'."))
            })
            .collect(),
        Column::Categorical(_) => {
            bail!("Column '{name}' is categorical; numeric column required for OLS.")
        }
    }
}

fn fit_ols(
    df: &DataFrame,
    y_name: &str,
    ind_vars: &[String],
    incl_constant: bool,
) -> Result<OlsResult> {
    let n = df.nrows();
    let y = extract_numeric(df, y_name)?;
    let mut x_cols = Vec::with_capacity(ind_vars.len() + usize::from(incl_constant));
    if incl_constant {
        x_cols.push(vec![1.0f64; n]);
    }
    for name in ind_vars {
        x_cols.push(extract_numeric(df, name)?);
    }

    let p = x_cols.len();
    if n <= p {
        bail!("Insufficient rows ({n}) for {p} regressors.");
    }

    let mut xtx = vec![0.0f64; p * p];
    let mut xty = vec![0.0f64; p];
    for i in 0..p {
        for (&x_ir, &y_r) in x_cols[i].iter().take(n).zip(y.iter().take(n)) {
            xty[i] += x_ir * y_r;
        }
        for j in i..p {
            let dot: f64 = x_cols[i]
                .iter()
                .take(n)
                .zip(x_cols[j].iter().take(n))
                .map(|(&a, &b)| a * b)
                .sum();
            xtx[i * p + j] = dot;
            xtx[j * p + i] = dot;
        }
    }

    let xtx_inv = invert_symmetric_gauss_jordan(&xtx, p)?;
    let mut params = vec![0.0f64; p];
    for i in 0..p {
        let mut s = 0.0f64;
        for j in 0..p {
            s += xtx_inv[i * p + j] * xty[j];
        }
        params[i] = s;
    }

    let mut rss = 0.0f64;
    for r in 0..n {
        let mut y_hat = 0.0f64;
        for j in 0..p {
            y_hat += x_cols[j][r] * params[j];
        }
        let res = y[r] - y_hat;
        rss += res * res;
    }
    let df_resid = (n - p) as f64;
    let sigma2 = rss / df_resid;
    let diag_cov = (0..p).map(|j| sigma2 * xtx_inv[j * p + j]).collect();

    Ok(OlsResult {
        params,
        diag_cov,
        df_resid,
    })
}

fn invert_symmetric_gauss_jordan(mat: &[f64], n: usize) -> Result<Vec<f64>> {
    let mut aug = vec![0.0f64; n * (2 * n)];
    for r in 0..n {
        for c in 0..n {
            aug[r * 2 * n + c] = mat[r * n + c];
        }
        aug[r * 2 * n + (n + r)] = 1.0;
    }

    for col in 0..n {
        let mut pivot_row = col;
        let mut max_abs = aug[col * 2 * n + col].abs();
        for r in (col + 1)..n {
            let v = aug[r * 2 * n + col].abs();
            if v > max_abs {
                max_abs = v;
                pivot_row = r;
            }
        }
        if max_abs < 1e-12 {
            bail!("Singular design matrix in OLS fit.");
        }
        if pivot_row != col {
            for c in 0..(2 * n) {
                aug.swap(col * 2 * n + c, pivot_row * 2 * n + c);
            }
        }
        let diag = aug[col * 2 * n + col];
        for c in 0..(2 * n) {
            aug[col * 2 * n + c] /= diag;
        }
        for r in 0..n {
            if r == col {
                continue;
            }
            let factor = aug[r * 2 * n + col];
            if factor != 0.0 {
                for c in 0..(2 * n) {
                    aug[r * 2 * n + c] -= factor * aug[col * 2 * n + c];
                }
            }
        }
    }

    let mut inv = vec![0.0f64; n * n];
    for r in 0..n {
        for c in 0..n {
            inv[r * n + c] = aug[r * 2 * n + (n + c)];
        }
    }
    Ok(inv)
}

/// Two-sided Student-t p-value using `I_{df / (df + t^2)}(df / 2, 1 / 2)`.
fn two_sided_t_pvalue(abs_t: f64, df: f64) -> f64 {
    if !abs_t.is_finite() {
        return 0.0;
    }
    if !df.is_finite() {
        // Normal limit: erfc(|t| / sqrt(2))
        return erfc_approx(abs_t / 2.0f64.sqrt());
    }
    let x = df / (df + abs_t * abs_t);
    regularized_incomplete_beta(0.5 * df, 0.5, x).clamp(0.0, 1.0)
}

fn regularized_incomplete_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let ln_bt = ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln();
    let bt = ln_bt.exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        bt * betacf(a, b, x) / a
    } else {
        1.0 - bt * betacf(b, a, 1.0 - x) / b
    }
}

fn betacf(a: f64, b: f64, x: f64) -> f64 {
    const MAX_IT: usize = 200;
    const EPS: f64 = 3e-12;
    const FPMIN: f64 = 1e-30;

    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c = 1.0f64;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < FPMIN {
        d = FPMIN;
    }
    d = 1.0 / d;
    let mut h = d;

    for m in 1..=MAX_IT {
        let mf = m as f64;
        let m2 = 2.0 * mf;
        let aa = mf * (b - mf) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < FPMIN {
            d = FPMIN;
        }
        c = 1.0 + aa / c;
        if c.abs() < FPMIN {
            c = FPMIN;
        }
        d = 1.0 / d;
        h *= d * c;

        let aa2 = -(a + mf) * (qab + mf) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa2 * d;
        if d.abs() < FPMIN {
            d = FPMIN;
        }
        c = 1.0 + aa2 / c;
        if c.abs() < FPMIN {
            c = FPMIN;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < EPS {
            break;
        }
    }
    h
}

fn ln_gamma(z: f64) -> f64 {
    const COEFFS: [f64; 9] = [
        0.9999999999998099,
        676.5203681218851,
        -1259.1392167224028,
        771.3234287776531,
        -176.6150291621406,
        12.507343278686905,
        -0.13857109526572012,
        9.984369578019572e-6,
        1.5056327351493116e-7,
    ];
    let z = z - 1.0;
    let mut x = COEFFS[0];
    for (i, &c) in COEFFS.iter().enumerate().skip(1) {
        x += c / (z + i as f64);
    }
    let t = z + 7.5;
    0.5 * (2.0 * PI).ln() + (z + 0.5) * t.ln() - t + x.ln()
}

fn erfc_approx(x: f64) -> f64 {
    // Abramowitz & Stegun 7.1.26
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let poly = t
        * (0.254829592
            + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    poly * (-x * x).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_handles_zero_variance_features_without_nan_or_inf() {
        let df1 = DataFrame::new(vec![
            (
                "y".to_owned(),
                Column::Numeric(vec![Some(5.0), Some(5.0), Some(5.0), Some(5.0)]),
            ),
            (
                "x".to_owned(),
                Column::Numeric(vec![Some(5.0), Some(5.0), Some(5.0), Some(5.0)]),
            ),
        ])
        .unwrap();
        let df2 = df1.clone();

        for dof_adjust in [true, false] {
            let combined = combine(&[df1.clone(), df2.clone()], "y", None, dof_adjust, false)
                .expect("combine should succeed");
            for term in &combined {
                assert!(
                    term.estimate.is_finite()
                        && term.std_error.is_finite()
                        && term.statistic.is_finite()
                        && term.p_value.is_finite(),
                    "non-finite value in term {:?} (dof_adjust={dof_adjust})",
                    term
                );
                if term.term == "x" {
                    assert_eq!(term.std_error, 0.0);
                    assert_eq!(term.statistic, 0.0);
                    assert!(term.df.is_finite());
                    assert_eq!(term.p_value, 1.0);
                }
            }
        }
    }
}
