# Publication guide

Maintainer: TOKYOSUPERGLAMOUR. Target first public version: v1.0.0 (stable). Start with a private GitHub repository named PeartoLauncher.

## Private validation

1. Create an empty private repository. Do not initialize it with a README, gitignore or license; those files are included here.
2. In the extracted source directory, run `git init -b main`, `git add .`, inspect `git diff --cached --stat` and `git status`, then commit with `git commit -m "Prepare PeartoLauncher v1.0.0"`. Use your own Git identity; do not embed credentials.
3. Add the private repository URL as origin (`git remote add origin <repository-url>`), then `git push -u origin main`. Review Windows x64 CI in Actions. Do not upload portable Data or downloaded files.
4. Complete every open item in RELEASE_CHECKLIST.md and the artwork register. Record proof of redistribution rights; public GitHub availability is not permission to reuse images. Replace unresolved assets before making the repository public.
5. Review Sign in with ChatGPT terms and privacy notices before enabling cloud functionality for public users. See https://openai.com/policies/sign-in-with-chatgpt-terms/ and https://developers.openai.com/siwc/quickstart.

## Stable publication

After all gates are satisfied and `python scripts/release_check.py --strict` succeeds, configure GitHub Settings > Secrets and variables > Actions > Variables: `RELEASE_APPROVED=true`. Create and push the annotated stable tag `git tag -a v1.0.0 -m "PeartoLauncher v1.0.0"` then `git push origin v1.0.0`. The workflow builds and creates a draft release, not a public release. Check the actual ZIP, checksum, notices, release notes, clean Windows installation and screenshots. Make the repository public and publish the draft manually only when ready. If any check is unresolved, do not enable the release gate.

The portable ZIP must contain only PeartoLauncher.exe. LICENSE, SHA256SUMS.txt and third-party notices are separate release assets. Additional mandatory third-party notices must be included before publication.
