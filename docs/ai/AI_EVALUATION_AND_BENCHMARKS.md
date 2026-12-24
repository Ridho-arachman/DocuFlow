# AI_EVALUATION_AND_BENCHMARKS.md — Model Evaluation Methodology

## Applicability: NOT APPLICABLE (current scope)

DocuFlow integrates **no AI models**. [PRD.md](../../docs/product/PRD.md) describes deterministic media processing only (Rust `image`, `lopdf`; PRD §4.1). There is no model to evaluate, no benchmark suite to maintain, and no accuracy/quality metric driven by inference.

## What "quality" means in DocuFlow instead

Output quality is deterministic and tested like any other software behavior:

- **Functional correctness:** each operation code produces a valid output file (E2E tests per operation — [TESTING.md](../../docs/engineering/TESTING.md) §6).
- **Processing reliability:** success rate, retry rate, DLQ rate are measured as SLIs (PRD §6.5) — these are the project's real "benchmarks".
- **Performance baselines:** per-operation processing duration measured in Week 3 spike and load tests ([PERFORMANCE.md](../../docs/engineering/PERFORMANCE.md) §4).
- **PDF compression quality bar:** if `lopdf` output quality is judged insufficient vs Ghostscript (PRD §4.1 allows both), the spike result must be recorded as an ADR with sample-file evidence — this is the closest thing DocuFlow has to a model evaluation, and it is a one-time engineering decision, not an ongoing benchmark.

## Activation condition

This document becomes applicable only if the PRD adds an AI/ML component (e.g., OCR, document classification). At that point it must define: evaluation datasets, metrics, regression gates, and cost budgets before the feature is implemented.

## Status

`NOT_APPLICABLE` — no AI models in scope.

## Related Documents

[PROMPT_ENGINEERING.md](PROMPT_ENGINEERING.md) · [MEMORY_AND_CONTEXT.md](MEMORY_AND_CONTEXT.md) · [PRD.md](../../docs/product/PRD.md) · [TESTING.md](../../docs/engineering/TESTING.md)