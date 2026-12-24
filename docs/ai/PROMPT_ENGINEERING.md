# PROMPT_ENGINEERING.md — AI Prompt Conventions

## Applicability: NOT APPLICABLE (current scope)

[PRD.md](../../docs/product/PRD.md) defines **no AI/LLM functionality**. DocuFlow's "engine" is deterministic file processing (Rust `image` and `lopdf` crates — PRD §4.1), not model inference. There are no prompts in the product, so there are no prompt-engineering conventions to enforce today.

## Rules for agents working in this repo

1. **Do not add AI features, LLM calls, prompt strings, or model dependencies** to DocuFlow. That would be an unapproved product change (violates [AGENTS.md](../../AGENTS.md) and PRD authority rules).
2. If a future requirement introduces AI (e.g., OCR-based document classification), it must first appear in the PRD, then this document gets activated with:
   - prompt versioning conventions (prompts as code, versioned + changelog'd),
   - input/output contract and guardrails,
   - injection-resistance rules for user-file-derived content,
   - evaluation hooks per [AI_EVALUATION_AND_BENCHMARKS.md](AI_EVALUATION_AND_BENCHMARKS.md).
3. AI assistants used **during development** (Codex, Claude Code, Cursor) are governed by [AGENTS.md](../../AGENTS.md) and [CODE_STYLE.md](../../docs/engineering/CODE_STYLE.md) §8 — not by this document.

## Status

`NOT_APPLICABLE` — re-evaluate only if the PRD gains an AI requirement.

## Related Documents

[AI_EVALUATION_AND_BENCHMARKS.md](AI_EVALUATION_AND_BENCHMARKS.md) · [MEMORY_AND_CONTEXT.md](MEMORY_AND_CONTEXT.md) · [PRD.md](../../docs/product/PRD.md)