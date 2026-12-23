# AGENTS.md

Operating rules for this repository. This file owns method and governance only; specifications own product behavior, contracts, stacks, and specifics.

## Authority and ownership

- `architecture.spec.md` owns cross-cutting scope pointers and the ownership index only. Each owning subproject owns its requirements in `<name>.spec.md` paired with `<name>.task.md`. The ownership index determines where a requirement lives.
- Local specifications own all specific behavior, interfaces, stacks, thresholds, and constraints. Other documents reference the owning section and reuse its terms without restating definitions.
- Do not duplicate requirements between root and local specs or across owners. Keep a requirement in exactly one authoritative document.
- Requirements carry stable `REQ-NNN` IDs. IDs are permanent: never renumber or reuse them; supersede in place and note the replacement. Former `REQ-069` is reserved and must not be reused.
- Non-impacting changes must not trigger cascading updates: if observable behavior and contracts are unchanged, do not edit specs, tasks, or unrelated owners, and do not propagate edits beyond the touched area. If impact is unclear, prove the absence of observable change before treating it as non-impacting.

## Spec-to-code workflow

1. **Find the owning requirement.** Use the ownership index to locate the owning spec and paired task for the change. Read and clarify the owning spec first; use the root spec only for cross-cutting changes. If no requirement covers the work, stop and establish whether a new or amended requirement is needed before writing code.
2. **Update the owning spec and task before code.** Any change to behavior, contracts, data handling, outputs, or errors must first update the owning spec and paired task, with user approval, then implement. Never slip a behavior change in as a fix, and never duplicate a local requirement into the root spec.
3. **Classify the change.**
   - *Refactor:* no intended change to observable behavior, outputs, contracts, or data handling; existing acceptance criteria remain satisfied. No spec update is required if non-impact is demonstrable; otherwise treat it as a behavior change.
   - *Bug fix:* if code violates a clear existing requirement, fix code and add or tighten focused tests. If the requirement is ambiguous or wrong, use the behavior-change path.
   - *Docs-only:* needs no tests by itself, but must not contradict the owning spec; fix a spec gap through the spec-first path, and never document undefined behavior.
4. **Implement minimally.** Match existing patterns, naming, and conventions. Delete code your change makes obsolete. Add no speculative dependencies, frameworks, scaffolding, or infrastructure not required by the owning spec.
5. **Validate safely.** Map acceptance criteria to focused, deterministic, isolated checks that fail when the criterion is violated. Test behavior and edge cases, not wiring, source text, or incidental defaults. Do not widen a local question into a full-suite or slow run. Report exactly what ran and what passed, failed, or was not run; never fabricate verification.
6. **Sync the paired task.** Mark checklist items only as verified. Add a short evidence note when checking `[x]`; leave incomplete items unchecked with an optional state note. Keep work logs and status narratives out of code and specs; task files are the tracking home.

## Paired task files

- Every `<name>.spec.md` pairs with a sibling `<name>.task.md`. The task file is a derived execution checklist against its spec and never overrides or redefines it.
- Reference stable `REQ-NNN` IDs explicitly and group entries by spec area. Use `[ ]` for pending or incomplete work and `[x]` only for verified-complete work. Optional inline `In progress` or `Blocked: <reason>` may annotate unchecked entries.
- When a spec gains or amends a requirement, sync its paired task in the same change without renumbering or reusing IDs. Root tasks track root-owned requirements; local tasks track local requirements. Do not claim progress before implementation exists.

## Developer decisions

- Record a real developer decision contemporaneously, at any stage, in the owning module's `<name>.decision.md` with the same stem as its `<name>.spec.md` and `<name>.task.md`, alongside them. Keep one decision record per module; create it only on the first real decision.
- Never create `decisions/` directories or repository-root decision records.
- Keep each active decision to brief context, choice, rationale, consequences, and relevant `REQ-NNN` references. A decision record is not a history ledger, staffing or approval log, and must not duplicate or restate specification content.
- Update an active decision when it is superseded; remove decisions that are obsolete or unrelated to the active work.
- Decisions never override specifications. Any behavior change goes through the owning spec and paired task first. Reference other modules only when a decision applies to them.

## Placement

- Every project or component must live in its own dedicated subdirectory below the repository root. Do not place application or library code, scripts, tests, project manifests, lockfiles, project config, site content, or build output at the root; project-specific files stay in their owning subtree.
- Root allows repository governance and metadata (`AGENTS.md`, `architecture.spec.md`, `architecture.task.md`, `.gitignore`), root CI workflow definitions (`.github/workflows/`), and local tool metadata (`.orca/`). Never place project payload in metadata locations.
- Before creating a file, check its path against the owning spec and owning subtree; avoid unnecessary new directories. Required stacks and tooling belong to the owning local spec, not this file.

## CI pinning (`.github/workflows/`)

- Workflow definitions live only under `.github/workflows/` as root metadata; no project payload or build output belongs there. CI-only changes need no spec or task update unless product behavior or contracts change.
- Every external GitHub Action must be pinned to a full immutable 40-hex commit SHA with an inline comment naming the exact upstream release version. Mutable tags, branches, and shortened SHAs are prohibited.
- Toolchains must be pinned to exact versions, never ranges or `latest`, with installer checksum or integrity verification. Dependency installs must use frozen lockfiles (`pnpm --frozen-lockfile`, `cargo --locked`, `uv --locked`).
- Workflows must use least-privilege permissions and must not persist generated contracts or auto-enable remote settings.

## Specification format (interfaces and DTOs)

- In every specification, interface/API and DTO definitions must be structured natural language: prose, lists, and tables under clear headings. Specs must not contain code blocks, pseudo-code, type syntax, JSON/YAML/schema dumps, or function/type signatures.
- For each interface or operation, state purpose, method, path, access and security requirements, inputs, outputs, success status, and error behavior. For each DTO field, state name, meaning, value domain, cardinality, presence versus nullability, constraints, and cross-field invariants.
- Exact identifiers and wire literals may appear as inline tokens, not as code definitions or schema blocks. Machine-readable schemas, type declarations, and generated artifacts belong in implementation only.

## Language

- Public-facing documentation, generated OpenAPI descriptions, README content, and WebUI user-visible text must be written in Simplified Chinese.
- Internal specifications, task files, agent guides, source code, comments, commands, and wire identifiers (routes, JSON field names, enum values, error codes, opaque IDs) remain in English. Localized text must not translate or rename those identifiers or change requirement labels or semantics.
- Localization must preserve the owning specification's meaning and contract.

## Commits

- Commit messages must follow Conventional Commits 1.0.0: a type, optional scope, and colon-space followed by an English summary. Mark breaking changes with `!` before the colon or a `BREAKING CHANGE:` footer.
