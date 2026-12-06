# AGENTS.md

Rules for agents and people working in this repository.

## Sign off; never add AI attribution

Every commit ends with a sign-off from **your own configured git identity**:

```
Signed-off-by: Your Name <you@example.com>
```

`git commit -s` appends it from `user.name` / `user.email`, which is the only
correct source. A sign-off is an attestation by the committer, so never copy
another contributor's line from an existing commit.

**No `Co-Authored-By` and no AI attribution footers in commit messages or pull
request descriptions.** Some agent harnesses add those trailers by default, so
check your message before committing. For Claude Code, `.claude/settings.json`
turns its trailers off for everyone working in this repository.
