# Release checklist

Use this checklist before publishing a public PMF build.

## Privacy

- Run `rg -n "sk-|api[_-]?key|token|secret|password|BEGIN .*KEY|/home/" .`.
- Do not commit `.env`, `logs/`, session transcripts, or local workspace outputs.
- Keep session logging opt-in with `--log-dir`; logs are plaintext.
- Review README privacy notes whenever tool behavior changes.

## Safety

- `read` and `edit` must reject paths outside the configured workspace.
- `bash` must remain single-command, read-only, and allowlist-based.
- Tool loops must have a max-round guard.
- Any new mutating tool needs an explicit conflict or confirmation strategy.

## Quality

- Run `cargo fmt --check`.
- Run `cargo test`.
- Run `cargo clippy --all-targets -- -D warnings` before tagging.
- Check `cargo tree` for unexpected dependency additions.

## Product readiness

- Verify the quick start from a clean checkout.
- Confirm `DEEPSEEK_API_KEY` missing errors are clear.
- Confirm `/help`, `/models`, `/model`, and `/thinking` work in the REPL.
- Test with a small throwaway repository before using a private workspace.
