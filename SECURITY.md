# Security

Please report security problems privately, not in a public issue:
use GitHub's **Report a vulnerability** button on the repository's Security tab
(https://github.com/kaorii-ako/Zorvik/security/advisories/new).

Include the zorvik version (`zorvik --version`), what you did, and what happened.
Do not include API keys; `zorvik doctor` output is safe to share.

Things we treat as security bugs: a tool call that runs without the prompt your mode promises,
a dangerous command that is not caught, writes outside the project without asking,
API keys written to logs or `doctor` output, and installer or update checksum bypasses.

Only the latest release gets fixes.
