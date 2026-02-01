# Sodot MPC Solana Example

A Rust example demonstrating key generation and 2-of-3 threshold signing on Solana using Sodot Vertex MPC servers.

## Quick Start

### 1. Configure

```bash
cp .env.example .env
```

Edit `.env` with your Vertex API keys:

```env
VERTEX_0_API_KEY=your-api-key-0
VERTEX_1_API_KEY=your-api-key-1
VERTEX_2_API_KEY=your-api-key-2
```

### 2. Run

```bash
cargo run
```

On first run, the example generates a new MPC key and displays your Solana address. Fund it via the [Solana Faucet](https://faucet.solana.com), then run again to execute a transfer.

## What This Example Does

1. **Key Generation** — Creates a 2-of-3 Ed25519 MPC key distributed across 3 Vertex servers
2. **Address Derivation** — Derives a Solana-compatible public address from the MPC key  
3. **Transaction Signing** — Signs a SOL transfer using threshold MPC (only 2 of 3 servers needed)
4. **Broadcast** — Submits the signed transaction to Solana devnet

## Key Persistence

Key metadata is saved to `key_metadata.json`. Delete this file to generate a new key:

```bash
rm key_metadata.json
```

## Requirements

- Rust 1.70+
- Access to 3 Sodot Vertex servers
- Devnet SOL for testing

## Learn More

- [Sodot Documentation](https://docs.sodot.dev)
- [Vertex API Reference](https://docs.sodot.dev/vertex-api-reference/)
