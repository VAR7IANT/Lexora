use std::env;
use std::fs;
use std::io::{Error, ErrorKind};
use std::time::{Duration, Instant};

use lexora_engine::{Engine, InputContext, Query};
use lexora_rime::RimeEngine;

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let bundle = args.next().ok_or_else(|| invalid("缺少预编译资源目录"))?;
    let corpus = args.next().ok_or_else(|| invalid("缺少 TSV 测试集"))?;
    if args.next().is_some() {
        return Err(invalid("参数应为预编译资源目录与 TSV 测试集").into());
    }
    let corpus = fs::read_to_string(corpus)?;
    let cases = corpus
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            line.split_once('\t')
                .filter(|(input, text)| !input.is_empty() && !text.is_empty())
                .ok_or_else(|| invalid("每行应包含编码和预期候选"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if cases.is_empty() {
        return Err(invalid("测试集为空").into());
    }

    let mut engine = RimeEngine::new(bundle)?;
    let context = InputContext::default();
    let mut top1 = 0;
    let mut top5 = 0;
    for &(input, expected) in &cases {
        let candidates = engine.candidates(&Query::new(input, 5, &context))?;
        top1 += usize::from(candidates.first().is_some_and(|c| c.text == expected));
        top5 += usize::from(candidates.iter().any(|c| c.text == expected));
    }

    const RUNS: usize = 100;
    let mut durations = Vec::with_capacity(cases.len() * RUNS);
    for _ in 0..RUNS {
        for &(input, _) in &cases {
            let start = Instant::now();
            let candidates = engine.candidates(&Query::new(input, 5, &context))?;
            durations.push(start.elapsed());
            std::hint::black_box(candidates);
        }
    }
    durations.sort_unstable();
    let percentile = |p: usize| -> Duration { durations[(durations.len() * p).div_ceil(100) - 1] };
    println!("librime {}", engine.info().version);
    println!("Top-1 {top1}/{}", cases.len());
    println!("Top-5 {top5}/{}", cases.len());
    println!(
        "{} 次组字查询，P50 {:.3} ms，P95 {:.3} ms",
        durations.len(),
        percentile(50).as_secs_f64() * 1000.0,
        percentile(95).as_secs_f64() * 1000.0,
    );
    Ok(())
}
