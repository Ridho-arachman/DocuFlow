# DESIGN_SYSTEM.md — DocuFlow Design System

> The PRD does not define brand colors, typography, or component specs. This document defines a **token structure and rules**; concrete palette/typography values below are **[Proposed]** and need brand approval before UI implementation. Brand assets available in repo root: `Logo DocuFlow_ Alur Dokumen Digital.png`, `Ikon Awan Dokumen Neon.png`, `favicon_io.zip`.

## 1. Brand Identity & Visual Direction

- **Product feel:** fast, trustworthy document engine; clean, functional, "quiet productivity". Credit-based tooling — the UI must constantly communicate **balance, cost, and job status** without clutter.
- **Visual language:** flat surfaces, soft shadows, rounded corners, generous whitespace; one accent color family; data-dense tables (ledger, job history) styled for scanability.
- **Logo/icon assets:** use the DocuFlow logo and neon cloud-document icon from repo root as brand marks; derive favicon set from `favicon_io.zip`. Do not redraw brand marks.

## 2. Color Tokens (CSS custom properties in Tailwind config)

Naming: `--color-{role}-{shade}`. Light mode is MVP default; dark mode is **[TBD/Proposed for post-MVP]** — PRD does not require it, so do not build it unprompted.

| Token | Proposed value | Role |
|---|---|---|
| `--color-primary-500` | `#2563EB` (blue 600-ish) | primary actions, links, active nav |
| `--color-primary-600` | `#1D4ED8` | hover/pressed |
| `--color-primary-50` | `#EFF6FF` | selected backgrounds |
| `--color-accent-500` | `#22D3EE` (cyan) | progress/SSE live indicators, success glow (ties to "neon" icon) |
| `--color-success-500` | `#16A34A` | succeeded jobs, positive ledger amounts |
| `--color-warning-500` | `#D97706` | expiring presign, retrying, low balance |
| `--color-danger-500` | `#DC2626` | failed jobs, destructive actions, negative ledger amounts |
| `--color-neutral-50…900` | Tailwind neutral scale | surfaces, text, borders |
| `--color-surface` | `#FFFFFF` | card background |
| `--color-surface-sunken` | `#F8FAFC` | page background |
| `--color-border` | `#E2E8F0` | hairlines |

Rules:
- Semantic status colors are reserved: success/warning/danger map to job & ledger states exactly as above; never use them decoratively.
- Credit amounts always render with the `+`/`−` sign and semantic color (ledger convention from [DATABASE.md](../../docs/architecture/DATABASE.md) §3.4).
- Contrast: text/background pairs must meet WCAG AA (see §9).

## 3. Typography

- **Font stack (proposed):** UI: `Inter, system-ui, sans-serif`; numeric/tabular data (balances, ledger): `font-variant-numeric: tabular-nums` with the same family; code/correlation IDs: `ui-monospace, SFMono-Regular, Menlo, monospace`.
- Scale (proposed, rem-based):

| Token | Size/line-height | Use |
|---|---|---|
| `text-xs` | 0.75/1rem | table meta, timestamps |
| `text-sm` | 0.875/1.25rem | body secondary, labels |
| `text-base` | 1/1.5rem | body |
| `text-lg` | 1.125/1.75rem | card titles |
| `text-xl` | 1.25/1.75rem | section titles |
| `text-2xl` | 1.5/2rem | page titles |
| `text-4xl` | 2.25/2.5rem | balance hero number |

- Weights: 400 body, 500 labels, 600 headings, 700 hero numbers. Max two families; no decorative fonts.

## 4. Spacing System

- 4px base grid. Tokens: `space-1`=4, `space-2`=8, `space-3`=12, `space-4`=16, `space-6`=24, `space-8`=32, `space-12`=48, `space-16`=64 px.
- Component padding: buttons `space-2 space-4`; cards `space-6`; page sections `space-8`–`space-12`.
- Never use arbitrary pixel values outside the scale; extend the scale via token addition (with review), not magic numbers.

## 5. Border Radius

| Token | Value | Use |
|---|---|---|
| `radius-sm` | 4px | inputs, tags |
| `radius-md` | 8px | buttons, cards |
| `radius-lg` | 12px | panels, modals |
| `radius-full` | 9999px | pills, badges, progress |

## 6. Shadows

| Token | Value (proposed) | Use |
|---|---|---|
| `shadow-xs` | `0 1px 2px rgb(0 0 0 / 0.05)` | subtle lift |
| `shadow-sm` | `0 2px 8px rgb(0 0 0 / 0.06)` | cards |
| `shadow-md` | `0 8px 24px rgb(0 0 0 / 0.10)` | dropdowns, modals |

No heavy/glowing shadows except the accent progress indicator (brand tie to neon icon).

## 7. Icons

- Icon set: **Lucide** (outline, 1.5–2px stroke) — **[Proposed]**; consistent 24px grid, `currentColor` stroke.
- Icon sizes: 16 (inline), 20 (buttons), 24 (standalone).
- Status icons: check-circle (succeeded), x-circle (failed), clock (queued/processing), alert-triangle (retrying/expired).

## 8. Core UI Components & States

Every component implements: `default, hover, focus-visible, active, disabled, loading` (+ `error`/`success` where applicable).

| Component | Notes |
|---|---|
| Button | variants: primary / secondary / ghost / danger; sizes sm/md; loading spinner replaces label, keeps width |
| Input / Textarea | label always visible; error text + `aria-describedby`; disabled vs readonly distinguished |
| BalanceCard | hero display of wallet balance; tabular numerals; low-balance warning state |
| TopUpPanel | credit package selector (simulated in MVP); idempotency handled by client generating the key |
| DropZone | drag-and-drop single file (Web); states: idle / hovering / validating / uploading (progress %) / error |
| JobStatusBadge | color-mapped job status per [DATABASE.md](../../docs/architecture/DATABASE.md) §4; live-updates via SSE |
| ProgressTracker | SSE-driven per-job progress bar + stage labels |
| LedgerTable | columns: date, type badge (TOPUP/DEBIT/REFUND), signed amount, reference (truncated, copyable), balance-after; cursor pagination |
| JobHistoryTable | filters: status, operation; row → detail with download link |
| TariffTable (admin) | operation, input→output, editable credit cost, save w/ audit |
| Toast/Alert | success/error/info; auto-dismiss success only; errors persist |
| Modal/Confirm | focus trap; destructive actions require explicit confirm |

**Mobile/desktop specifics:** batch upload UI (Desktop, max 3 parallel uploads — PRD §4.3B) and compact single-column flows (Mobile — PRD §4.3C) are Phase 2/3 scope; design tokens must support them but do not build them in MVP.

## 9. Accessibility

- WCAG 2.1 AA target: contrast ≥ 4.5:1 body text, ≥ 3:1 large text/UI components.
- Full keyboard navigability; visible `focus-visible` rings (2px primary offset 2px).
- Semantic HTML: landmarks, one `h1` per page, labeled inputs, table `caption`/`scope`.
- Live regions: SSE job status updates announced via `aria-live="polite"`; progress bars use `role="progressbar"` with `aria-valuenow`.
- Respect `prefers-reduced-motion`: disable non-essential animation.
- Touch targets ≥ 44×44px (see [RESPONSIVE.md](../../docs/engineering/RESPONSIVE.md)).

## 10. Dark / Light Mode

PRD does not require dark mode. MVP ships **light mode only**. If added later: invert via the same semantic tokens (`--color-surface`, `--color-text`, ...), never per-component overrides.

## 11. Design Consistency Rules

1. All colors/radii/shadows/spacing come from tokens; no hex literals in components.
2. Job/ledger state colors are fixed by §2 — components must not remap them.
3. New component ⇒ added to this table with its state list before implementation.
4. Copy conventions: sentence case for UI labels; credit amounts written `3 credits`; never "points"/"coins".
5. Tailwind is the styling mechanism (PRD stack); tokens exposed as Tailwind theme extension so utilities stay consistent.

## 12. Related Documents

[AGENTS.md](../../AGENTS.md) · [APP_FLOW.md](APP_FLOW.md) · [RESPONSIVE.md](../../docs/engineering/RESPONSIVE.md) · [TRD.md](../../docs/architecture/TRD.md)