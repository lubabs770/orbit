# Orbit progress

Plan: docs/superpowers/plans/2026-12-21-orbit-m1-core-editor.md (M1, 13 tasks)

## Done
- Design spec approved; repo initialised (personal, noreply identity verified on GitHub)
- Task 1: workspace scaffold + CI (green on macOS/Linux/Windows)
- Task 2: selection primitives
- Task 3: changesets, transactions, linear undo history (opus review pending)

## Doing
- Task 4: editor state, motions, Helix command set, keystroke test harness

## Next
- Apply opus plan review findings; Tasks 5-13

## Decisions taken for Sam (open items, sensible defaults)
- Default shipped theme: `terminal` until Sam picks one.
- M1 grammars statically linked (rust, lua, python, markdown, toml, json); dynamic runtime/grammars is a follow-up.
- M1 ships 3-4 ported Helix themes; bulk port is a follow-up.

## Blockers
- (none) — note: Fable unavailable, consults use opus.
