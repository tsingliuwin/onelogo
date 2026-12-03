# OneLogo auto-update configuration

OneLogo uses a **shared R2 bucket (`opensource`)** with per-product subdirectories
for all open-source auto-updates. Each product gets its own folder, keypair, and
`latest.json` manifest — but the bucket credentials are shared, so a new
product only needs: its own `release.yml` (copy + change `PRODUCT_DIR`),
a keypair, and a `MANIFEST_URL`.

```
s3://opensource/
  onelogo/
    onelogo-v0.1.0-win-x64.zip + .sig
    onelogo-v0.1.0-win-x64-setup.exe
    onelogo-latest.json
  <future-product>/
    ...
```

## 1. Generate a minisign keypair (per product)

```sh
cargo run --example gen_minisign_keypair -- "<your-password>"
```

## 2. Bake the public key into the app

In `src/updater.rs`:
```rust
pub const MINISIGN_PUBKEY: &str = "<base64 line from minisign.pub>";
```

## 3. Point the client at the manifest

In `src/updater.rs`:
```rust
pub const MANIFEST_URL: &str = "https://<cdn>/onelogo/onelogo-latest.json";
```
Note the `/onelogo/` prefix — the product's subfolder in the shared bucket.

## 4. Shared bucket (one-time, reused across products)

Create a Cloudflare R2 bucket named `opensource` with a public read URL.
Set these once per GitHub org/account, share across all product repos:

**Secrets** (per product repo, or at org level):
- `R2_ENDPOINT` — R2 S3 endpoint
- `R2_BUCKET` — `opensource`
- `R2_ACCESS_KEY_ID` / `R2_SECRET_ACCESS_KEY` — R2 API token

**Variables**:
- `CDN_BASE` — the bucket's public CDN URL

## 5. Per-product secrets

- `MINISIGN_PRIVATE_KEY` — contents of `minisign.key`
- `MINISIGN_PRIVATE_KEY_PASSWORD` — the password

## 6. Release flow

```sh
git tag v0.1.0 && git push github v0.1.0
```

CI builds → NSIS installer + minisign-signed zip → uploads to
`s3://opensource/onelogo/` → generates `onelogo-latest.json` → GitHub Release.
