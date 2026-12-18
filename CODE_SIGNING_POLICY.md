# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

## What is signed

Only the Windows installers and executables of Tez Connect built by the GitHub Actions workflow
`.github/workflows/build-windows.yml` of this repository, from a commit on the `main` branch or a release tag.
Nothing built on a developer's computer is signed.

The Microsoft Store package (MSIX) is signed by Microsoft through the Store, not with this certificate.

## Team roles

| Role | Who |
|---|---|
| Committers and reviewers | [@impuLseUZ](https://github.com/impuLseUZ) |
| Approvers (approve each signing request) | [@impuLseUZ](https://github.com/impuLseUZ) |

All team members use multi-factor authentication for GitHub and SignPath.

## Process

1. Changes reach `main` through pull requests.
2. A release tag (`v0.2.1` …) runs the Windows workflow on GitHub-hosted runners; it builds the installer from
   the tagged source and submits it to SignPath.
3. An approver checks the request (version, commit, workflow run) and approves it; SignPath signs the files and
   the workflow publishes them in the GitHub release and on [tezconnect.uz](https://tezconnect.uz).

## Privacy

See [PRIVACY.md](PRIVACY.md): the program transfers data only as described there.
