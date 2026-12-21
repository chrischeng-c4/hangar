## Submit a requested local pipeline

For a requested local pipeline, use `rusterm help pipeline` or `rusterm_pipeline_profiles` and `rusterm_pipeline_submit`. Submit once with a stable key and report the run ID. Rusterm schedules the work. Leave profile configuration and logins to the user.

Use the configured checkout. Read the role and check names with `rusterm_pipeline_profiles` (absolute project path). For local development, the built-in `crew-ship-local` template requires planner, sa, dev, reviewer, and project-tests. The user selects provider accounts in Agent profiles. Never put credentials or shell commands in a submission.

```sh
rusterm pipeline submit --template crew-ship-local --goal 'Add regression tests for invalid input' --key input-tests-1
rusterm pipeline status <run-id>
```

For a custom graph submit a file or pass a pipeline object to `rusterm_pipeline_submit`. Give every task a unique id, one role or check, an optional prompt, and a list of prerequisite IDs in needs. Every write task must reach both a check and a reviewer. Use the same submission key across transport retries. A queued response acknowledges submission. Only a passed run has cleared all gates. Report the result worktree and SHA. A paused run can require a human decision or login. Never send approval text to a terminal automatically.
