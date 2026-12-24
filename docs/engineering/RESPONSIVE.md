# RESPONSIVE.md — DocuFlow Responsive Behavior

> Applies to the web client (MVP) and the shared UI reused by Tauri desktop (Phase 2). The PRD defines platforms but no breakpoints; the values here are **[Proposed]** and must be implemented consistently via Tailwind defaults. Mobile-app-specific layout is Phase 3 ([PRD.md](../../docs/product/PRD.md) §7).

## 1. Breakpoints (Tailwind defaults — confirmed choice)

| Token | Width | Target |
|---|---|---|
| base | < 640px | phone |
| `sm` | ≥ 640px | large phone / small tablet |
| `md` | ≥ 768px | tablet |
| `lg` | ≥ 1024px | laptop |
| `xl` | ≥ 1280px | desktop |
| `2xl` | ≥ 1536px | wide desktop |

Rules:
- Mobile-first: base styles are the phone layout; larger breakpoints override.
- No device-specific hacks; layout adapts by breakpoint only.
- Desktop Tauri window is resizable — UI must work from 768px up (min window size TBD at Phase 2).

## 2. Layout Behavior

### 2.1 App shell
- **< md:** single column; top app bar; navigation in a slide-out drawer or bottom nav (choose one at scaffold; bottom nav preferred for thumb reach).
- **≥ md:** persistent sidebar (collapsible) + content area; max content width ~1200px centered on `2xl`.

### 2.2 Key pages
| Page | Phone | Tablet | Desktop |
|---|---|---|---|
| Dashboard | stacked cards: balance → upload → recent jobs → ledger (ledger becomes card list) | 2-col: balance+upload / jobs; ledger table | sidebar + 3-zone grid; full ledger table |
| Upload flow | full-screen stepper; dropzone replaced by "Choose file" button | stepper, dropzone active | drag-and-drop dropzone + side panel with job details |
| Ledger | card list (date, type badge, signed amount) + "load more" | table, fewer columns | full table + filters |
| Job detail | single column, sticky status header | 2-col | 2-col with SSE progress panel |
| Admin (tariffs/health) | read-mostly, tables → stacked cards | table | full tables + Grafana embeds |

### 2.3 Tables
- Below `md`, tables convert to stacked cards or horizontal scroll with sticky first column — never shrink text below `text-sm`.
- Ledger/job tables use cursor pagination ("Load more") on all sizes (see [API.md](../../docs/architecture/API.md) §6).

## 3. Component Responsive Rules

- Buttons: full-width on phone in forms/steppers; auto-width elsewhere. Minimum touch target 44×44px (see §5).
- Inputs: font-size ≥ 16px on phone (prevents iOS zoom); labels always visible.
- Modal → bottom sheet on phone (**[Recommendation]**); focus trap on all sizes.
- Dropzone: drag-and-drop enabled ≥ `md` only; phone shows file-picker button (touch drag-and-drop is unreliable).
- Progress/status badges: truncate labels, keep status color + icon (icon-first on phone).
- Numbers (balance, credits): tabular-nums, never wrap mid-number; scale down via `text-2xl`→`text-xl` on phone, not by shrinking below legibility.

## 4. Touch vs Pointer

- All interactive elements keyboard-accessible AND touch-operable (no hover-only affordances; hover states are enhancements).
- Swipe gestures optional; if used, always provide a button equivalent.
- `prefers-reduced-motion`: disable slide/progress animations, keep state changes instant.

## 5. Accessibility (responsive-specific)

- WCAG 2.1 AA (full rules: [DESIGN_SYSTEM.md](../../docs/product/DESIGN_SYSTEM.md) §9).
- Touch targets ≥ 44×44px with ≥ 8px spacing.
- Reflow content at 320px width without horizontal scrolling (except data tables with sanctioned scroll pattern).
- Text scales to 200% browser zoom without loss of content/function.
- Focus order matches visual order at every breakpoint (drawer/sidebar changes must not break tab order).

## 6. Performance-Aware Responsiveness

- Images/thumbnails in job lists served via presigned URLs at processing-time-generated sizes (if thumbnail feature is used — `IMG_RESIZE` exists per PRD §4.1); no full-size previews in lists.
- SSE/polling updates must not re-render whole tables (row-level updates) on low-end devices.
- Budgets: see [PERFORMANCE.md](PERFORMANCE.md).

## 7. Related Documents

[DESIGN_SYSTEM.md](../../docs/product/DESIGN_SYSTEM.md) · [APP_FLOW.md](../../docs/product/APP_FLOW.md) · [PERFORMANCE.md](PERFORMANCE.md) · [PRD.md](../../docs/product/PRD.md)