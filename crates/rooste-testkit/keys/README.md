# Test-only keys

These keys exist only for automated tests. They are public, so **never** use them anywhere else.

| File | Purpose |
|---|---|
| `id_ed25519` | Ed25519 client key |
| `id_ed25519_encrypted` | Ed25519 client key, passphrase `rooste` |
| `id_rsa` | RSA 3072 client key |
| `id_mldsa44_ed25519` | Post-quantum ML-DSA-44 + Ed25519 client key (made by OpenSSH 10.6 `ssh-keygen`) |
| `host_ed25519` | Host key of the in-process test server |

The client public keys are also in `../docker/authorized_keys`.
