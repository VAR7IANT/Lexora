#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use lexora_desktop::{
    lexora_close, lexora_event, lexora_open, lexora_reset, lexora_text, LexoraState,
};

type Case<'a> = (&'a str, &'a str, &'a str);

fn cases(data: &str) -> Result<Vec<Case<'_>>, &'static str> {
    data.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            let rows = (fields.next(), fields.next(), fields.next(), fields.next());
            match rows {
                (Some(group), Some(code), Some(expected), None)
                    if !group.is_empty() && !code.is_empty() && !expected.is_empty() =>
                {
                    Ok((group, code, expected))
                }
                _ => Err("Invalid corpus row"),
            }
        })
        .collect()
}

fn candidate(id: u64, index: u32) -> Result<String, &'static str> {
    let mut bytes = [0u8; 4096];
    let mut size = 0;
    // SAFETY: bytes and size are disjoint, writable stack storage.
    let result = unsafe { lexora_text(id, 2, index, bytes.as_mut_ptr(), 4096, &mut size) };
    if result != 0 {
        return Err("Candidate read failed");
    }
    String::from_utf8(bytes[..size as usize].to_vec()).map_err(|_| "Invalid candidate encoding")
}

fn measure(id: u64, cases: &[Case<'_>]) -> Result<(), &'static str> {
    if cases.is_empty() {
        return Err("Corpus is empty");
    }
    let mut stats = BTreeMap::<&str, (usize, usize, usize)>::new();
    let mut samples = Vec::new();
    for pass in 0..20 {
        for &(group, code, expected) in cases {
            if lexora_reset(id) != 0 {
                return Err("Session reset failed");
            }
            let mut state = LexoraState::default();
            for byte in code.bytes() {
                let start = Instant::now();
                // SAFETY: state is writable and properly aligned.
                let result = unsafe { lexora_event(id, 1, u32::from(byte), &mut state) };
                if result != 0 || state.flags & 1 == 0 {
                    return Err("Composition key failed");
                }
                if pass != 0 {
                    samples.push(start.elapsed());
                }
            }
            if pass == 0 {
                let candidates = (0..state.candidate_count)
                    .map(|index| candidate(id, index))
                    .collect::<Result<Vec<_>, _>>()?;
                let group = stats.entry(group).or_default();
                group.0 += usize::from(candidates.first().is_some_and(|text| text == expected));
                group.1 += usize::from(candidates.iter().any(|text| text == expected));
                group.2 += 1;
            }
        }
    }
    samples.sort_unstable();
    let percentile = |p: usize| -> Duration { samples[(samples.len() * p).div_ceil(100) - 1] };
    for (group, (top1, top5, size)) in stats {
        println!("{group}\tTop-1={top1}/{size}\tTop-5={top5}/{size}");
    }
    println!(
        "{} key events\tP50 {:.3} ms\tP95 {:.3} ms",
        samples.len(),
        percentile(50).as_secs_f64() * 1000.0,
        percentile(95).as_secs_f64() * 1000.0
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [bundle, corpus] = args.as_slice() else {
        return Err("Usage: alpha_quality BUNDLE CORPUS".into());
    };
    let bundle = Path::new(bundle)
        .to_str()
        .ok_or("Bundle path is not UTF-8")?;
    let contents = fs::read_to_string(corpus)?;
    let cases = cases(&contents)?;
    let mut id = 0;
    // SAFETY: The path is a live UTF-8 string and id has writable storage.
    if unsafe { lexora_open(bundle.as_ptr(), u32::try_from(bundle.len())?, &mut id) } != 0 {
        return Err("Lexora bundle could not be opened".into());
    }
    let result = measure(id, &cases);
    let close = lexora_close(id);
    result?;
    if close != 0 {
        return Err("Session close failed".into());
    }
    Ok(())
}
