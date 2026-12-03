# OneLogo auto-update configuration

OneLogo ships a self-hosted auto-updater. On launch it polls a `latest.json`
manifest, and if a newer version exists it downloads the platform artifact,
verifies a minisign signature, swaps the running binary in place, and restarts.

## 1. Generate a minisign keypair

```sh
cargo run --example gen_minisign_keypair -- "<your-password>"
```

Writes `minisign.pub` + `minisign.key` in the current directory and prints
the public key's base64 line.

## 2. Bake the public key into the app

In `src/updater.rs`, set:

```rust
pub const MINISIGN_PUBKEY: &str = "<base64 line from minisign.pub>";
```

(Copy the **second line** of `minisign.pub` — the base64 string, not the
`untrusted comment:` line.)

## 3. Point the client at the manifest

In `src/updater.rs`, set `MANIFEST_URL`:

```rust
pub const MANIFEST_URL: &str = "https://<your-cdn>/onelogo-latest.json";
```

## 4. Provision a CDN / R2 bucket

Create a Cloudflare R2 bucket (or any S3-compatible store) with a **public**
read URL, e.g. `https://cdn.example.com`. The release workflow uploads:
- `onelogo-<tag>-win-x64.zip` + `.sig`
- `onelogo-<tag>-win-x64-setup.exe`
- `onelogo-latest.json`

## 5. Set GitHub repository Variables + Secrets

In the GitHub repo **Settings → Secrets and variables → Actions**:

**Variables** (non-secret):
- `CDN_BASE` — the public CDN base URL, e.g. `https://cdn.example.com`

**Secrets**:
- `R2_ENDPOINT` — R2 S3 endpoint, e.g. `https://<account>.r2.cloudflarestorage.com`
- `R2_BUCKET` — bucket name, e.g. `onelogo`
- `R2_ACCESS_KEY_ID` / `R2_SECRET_ACCESS_KEY` — R2 API token with write access
- `MINISIGN_PRIVATE_KEY` — the **entire contents** of `minisign.key`
- `MINISIGN_PRIVATE_KEY_PASSWORD` — the password you set in step 1

## 6. Release flow (automatic)

Push a `v*` tag (`git tag v0.1.0 && git push github v0.1.0`). The
`release.yml` workflow:

1. **build** (Windows): `cargo build --release`, then:
   - zip with `onelogo.exe` at root (manual download + updater artifact)
   - NSIS installer (`onelogo-<tag>-win-x64-setup.exe`, per-user install, no UAC)
   - minisign signature (`.sig`)
2. **release**: uploads everything to the CDN, generates `latest.json`,
   creates a GitHub Release.

Running clients poll `onelogo-latest.json` (with cache-busting), and when a
newer version is found, download + verify + swap + restart.
