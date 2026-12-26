## Problem and resulting behavior

Describe the user-visible problem and what happens after this change. Link the issue if there is one. Use invented data in examples.

## Verification

Record the commands actually run and their results. Include consumer output for changed behavior; explain any check that could not run.

```text
bash scripts/check.sh
Result:
```

For a source export, create it with `python3 scripts/public-export.py <new destination>` (the script creates the folder and refuses an existing one), then run `python3 scripts/public-export.py <destination> --scan` and include its PASS line. A local workflow dry run is not a hosted CI run. Report open cargo-deny findings separately from check.sh.

## Review checks

- [ ] The change stays within the issue's scope, with a regression check for non-trivial logic.
- [ ] README and security/privacy information describe the shipped behavior.
- [ ] No personal records, credentials, private launch links, internal paths, build output or installed dependencies are included.
- [ ] Authentication, owner isolation, explicit review/approval/Send, and manual-only real employer sites remain intact.
- [ ] If owner data changed: private export, deletion, backup/restore (including old backups), and anonymous/foreign-account checks cover it.
- [ ] If dependencies or adapted code changed: locked dependencies and generated license notices were reviewed and checked.
