# NLH CLI launcher

After the package is published, run `npx nlh agent --help` or pin a release with
`npx nlh@<version> agent --help`. The launcher forwards arguments, standard
streams, working directory, environment, and exit status to the Rust CLI.
See the [AI agent guide](https://nlh-rs.github.io/NLH/guide/ai-agents) for usage.

## Requirements and limitations

- Node.js 22 or later and a supported platform: macOS 13+ (arm64 or x64),
  Linux (arm64 or x64, static binaries with no system libc dependency), or
  Windows x64. The binary is selected for the architecture of the running
  Node process. Windows arm64 and mobile systems have no native prebuilt asset.
- The launcher downloads the binary from the matching `v<version>` GitHub
  release **on each invocation**. It needs HTTPS access to GitHub Releases
  (including the asset CDN) and a writable, executable temp directory. There
  are no npm install scripts and no persistent binary cache.
- The launcher runs the binary only if its SHA-256 matches the digest included
  in the npm package, then removes the temporary copy when the command exits.
  It does not fetch a replacement checksum, fall back to `latest`, or run an
  unverified local executable. Integrity does not constitute OS code signing.
- Offline or unsupported systems can build the CLI from the matching source
  tag (`cargo install --path . --locked`) or download and verify a release
  binary separately using `nlh-cli-SHA256SUMS`.
- This is the Rust CLI, not the desktop installer or a bundle of web assets.
  Available commands depend on the pinned Rust release.

## Maintainer release procedure

The tag-triggered GitHub Release workflow builds the raw CLI binaries and
attaches them with `nlh-cli-SHA256SUMS`. Do not replace the binaries at an
existing tag; release fixes under a new version instead.

npm publication is separate and opt-in. Set up the GitHub `npm` environment
with required reviewers and restrict deployment to version tags. Once the
matching GitHub Release is public, an authorized maintainer can dispatch the
Release workflow from that tag:

```sh
gh workflow run release.yml --ref vX.Y.Z -f publish_npm=true
```

For first publication, use a short-lived granular npm token able to create the
public package, stored as the `NPM_TOKEN` environment secret. Then configure npm
Trusted Publishing for `NLH-rs/NLH`, `release.yml`, environment `npm`, and remove
the bootstrap secret. Publication checks all release digests, smoke-tests
`agent --help`, and publishes with provenance. Stable releases use the `latest`
dist-tag; prereleases use `next`.

`npm/package.json` deliberately starts private at `0.0.0`. The workflow stages
a public package at the Cargo version from the tag; there is no separate npm
version to bump.
