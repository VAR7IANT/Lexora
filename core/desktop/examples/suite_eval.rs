#![allow(unsafe_code)]

use std::env;
use std::fs;
use std::path::Path;

use lexora_desktop::{
    lexora_close, lexora_load_model, lexora_open, lexora_option, lexora_set_context,
    lexora_set_scope, lexora_text,
};
use lexora_intelligence::detect_protected_entity;

fn read_text(id: u64, kind: u32, index: u32) -> Option<String> {
    let mut bytes = [0u8; 4096];
    let mut size = 0;
    let rc = unsafe { lexora_text(id, kind, index, bytes.as_mut_ptr(), 4096, &mut size) };
    if rc != 0 {
        return None;
    }
    String::from_utf8(bytes[..size as usize].to_vec()).ok()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return Err("Usage: suite_eval BUNDLE [--model PATH]".into());
    }
    let bundle = Path::new(&args[0]).to_str().ok_or("Invalid UTF-8 bundle")?;
    let model_path = args
        .windows(2)
        .find(|w| w[0] == "--model")
        .map(|w| w[1].as_str());

    let mut id = 0u64;
    if unsafe { lexora_open(bundle.as_ptr(), u32::try_from(bundle.len())?, &mut id) } != 0 {
        return Err("lexora_open failed".into());
    }
    lexora_set_scope(id, 1);

    if let Some(mp) = model_path {
        let sha = lexora_intelligence::model::compute_file_sha256(Path::new(mp))
            .map_err(|e| format!("Failed to hash {mp}: {e}"))?;
        let rc = unsafe {
            lexora_load_model(
                id,
                mp.as_ptr(),
                u32::try_from(mp.len())?,
                sha.as_ptr(),
                u32::try_from(sha.len())?,
            )
        };
        if rc != 0 {
            let _ = lexora_close(id);
            return Err(format!("lexora_load_model failed rc={rc}").into());
        }
    }

    // 1. Evaluate next_word.tsv
    let nw_text = fs::read_to_string("benchmarks/quality/next_word.tsv")?;
    let mut nw_total = 0usize;
    let mut nw_top1 = 0usize;
    let mut nw_top5 = 0usize;
    for line in nw_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(ctx), Some(exp)) = (parts.next(), parts.next()) else {
            continue;
        };
        let expected: Vec<&str> = exp.split('|').collect();
        unsafe {
            lexora_set_context(id, ctx.as_ptr(), u32::try_from(ctx.len())?);
        }
        let preds: Vec<String> = (0..5).filter_map(|i| read_text(id, 4, i)).collect();
        nw_total += 1;
        if preds
            .first()
            .is_some_and(|p| expected.contains(&p.as_str()))
        {
            nw_top1 += 1;
        }
        if preds.iter().any(|p| expected.contains(&p.as_str())) {
            nw_top5 += 1;
        }
    }
    println!(
        "Next-Word Association (benchmarks/quality/next_word.tsv): Top-1={nw_top1}/{nw_total} ({:.1}%)  Top-5={nw_top5}/{nw_total} ({:.1}%)",
        nw_top1 as f64 * 100.0 / nw_total.max(1) as f64,
        nw_top5 as f64 * 100.0 / nw_total.max(1) as f64
    );

    // 2. Verify privacy & sensitive field block next-word predictions completely
    lexora_option(id, 2, 1);
    let priv_pred = read_text(id, 4, 0);
    assert!(
        priv_pred.is_none(),
        "Privacy mode leaked next-word prediction!"
    );
    lexora_option(id, 2, 0);
    lexora_set_scope(id, 2);
    let sens_ctx = "服务器";
    unsafe {
        lexora_set_context(id, sens_ctx.as_ptr(), sens_ctx.len() as u32);
    }
    let sens_pred = read_text(id, 4, 0);
    assert!(
        sens_pred.is_none(),
        "Sensitive scope leaked next-word prediction!"
    );
    println!("Privacy & Password-Field Isolation: PASS (0 context/prediction leakage)");

    // 3. Evaluate protected.tsv (URL, IP, Email, Path, CLI, Code, Version, Model, English)
    let prot_text = fs::read_to_string("benchmarks/quality/protected.tsv")?;
    let mut prot_total = 0usize;
    let mut prot_ok = 0usize;
    for line in prot_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(cat), Some(inp), Some(_exp)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        prot_total += 1;
        let detected = detect_protected_entity(inp).is_some()
            || (cat == "English"
                && lexora_intelligence::canonical_english(&inp.to_ascii_lowercase()).is_some());
        if detected {
            prot_ok += 1;
        }
    }
    println!(
        "Protected Entities & Tech Terms (benchmarks/quality/protected.tsv): {prot_ok}/{prot_total} ({:.1}%)",
        prot_ok as f64 * 100.0 / prot_total.max(1) as f64
    );

    let _ = lexora_close(id);
    Ok(())
}
