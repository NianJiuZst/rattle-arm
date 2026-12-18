# Repros

No new distinct compiler, verifier, optimizer, or codegen bugs were encountered while building `apps/json_tool` on `0182002`.

The compiler/verifier issues still present in `0182002` that were observed again during `json_tool` development already have minimal standalone reproductions under `apps/csv_stats/repros/`:

- `apps/csv_stats/repros/cross_module_verify_span/` (`#D4`)
- `apps/csv_stats/repros/method_call_in_requires.rt` (`#D1`)
- `apps/csv_stats/repros/mut_ref_in_if_loses_postcondition.rt` (`#D2`)
- `apps/csv_stats/repros/break_drops_loop_invariant.rt` (`#D3`)
