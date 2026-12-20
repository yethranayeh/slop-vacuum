## Deleting files

Never delete files yourself. This includes `rm`, `find -delete`, `git clean`
and delete calls in scripts. Do not empty a file to get rid of it.

Run this instead: `slopvac put --reason "why these can go" <paths>`

- It moves the files to `~/SlopVacuum`, where I review and delete them.
- It is only for files that should go away. Rename and move files as usual.
- You do not need approval for files you created or files the task makes
  obsolete. Ask first about anything else.
- In the same reply, tell me what you put out, why, and the batch path.
- If `slopvac` is missing, refuses a path or fails, leave the files in place
  and tell me.
- Never change or remove anything in `~/SlopVacuum`.
- Do not put out credentials or keys. Tell me where they are instead.
