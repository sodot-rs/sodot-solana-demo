//! Sodot MPC Solana Example
//!
//! This example demonstrates how to use a cluster of 3 Sodot Vertex servers
//! to create a 2-of-3 Ed25519 MPC key, derive a Solana address, and sign
//! a SOL transfer transaction on Solana devnet.
//!
//! ## Setup
//! 1. Copy `.env.example` to `.env` and fill in your API keys
//! 2. Run with `cargo run`
//!
//! ## Key Persistence
//! Key metadata is stored in `key_metadata.json`. If this file exists,
//! the example will reuse the existing key instead of generating a new one.

use anyhow::{anyhow, Result};
use futures::future::join_all;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use solana_client::rpc_client::RpcClient;
use solana_sdk::{
    message::Message,
    pubkey::Pubkey,
    signature::Signature,
    transaction::Transaction,
};
use solana_system_interface::instruction as system_instruction;
use std::fs;
use std::path::Path;
use std::str::FromStr;

// ============================================================================
// Configuration
// ============================================================================

/// Number of MPC parties (Vertex servers)
const N: u16 = 3;
/// Signing threshold (2-of-3)
const T: u16 = 2;
/// File to persist key metadata
const KEY_METADATA_FILE: &str = "key_metadata.json";
/// Hardcoded recipient address for the SOL transfer demo
const RECIPIENT_ADDRESS: &str = "CwBEA8QvJqNLYBPZcFNoZ6skfzUyvnMsT7yfdhxvcLtc";
/// Amount of SOL to transfer (in lamports, 1 SOL = 1_000_000_000 lamports)
const TRANSFER_AMOUNT_LAMPORTS: u64 = 1_000_000; // 0.001 SOL

/// Vertex server configuration
#[derive(Clone)]
struct Vertex {
    url: String,
    api_key: String,
}

/// Persisted key metadata
#[derive(Serialize, Deserialize, Clone)]
struct KeyMetadata {
    key_ids: Vec<String>,
    public_key_hex: String,
    solana_address: String,
}

// ============================================================================
// Vertex API Types
// ============================================================================

#[derive(Serialize)]
struct CreateRoomRequest {
    room_size: u16,
}

#[derive(Deserialize)]
struct CreateRoomResponse {
    room_uuid: String,
}

#[derive(Deserialize)]
struct NewKeyResponse {
    key_id: String,
    keygen_id: String,
}

#[derive(Serialize)]
struct KeygenRequest {
    room_uuid: String,
    key_id: String,
    num_parties: u16,
    threshold: u16,
    others_keygen_ids: Vec<String>,
}

#[derive(Serialize)]
struct DerivePubKeyRequest {
    key_id: String,
    derivation_path: Vec<u32>,
}

#[derive(Deserialize)]
struct DerivePubKeyResponse {
    pubkey: String,
}

#[derive(Serialize)]
struct SignRequest {
    room_uuid: String,
    key_id: String,
    msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    derivation_path: Option<Vec<u32>>,
}

#[derive(Deserialize)]
struct SignResponse {
    signature: String,
}

// ============================================================================
// Vertex API Client
// ============================================================================

/// Create a room for MPC operations
async fn create_room(client: &Client, vertex: &Vertex, room_size: u16) -> Result<String> {
    let response = client
        .post(format!("{}/create-room", vertex.url))
        .header("Authorization", &vertex.api_key)
        .json(&CreateRoomRequest { room_size })
        .send()
        .await?
        .error_for_status()?
        .json::<CreateRoomResponse>()
        .await?;

    Ok(response.room_uuid)
}

/// Initialize key generation for a Vertex (get keygen_id and key_id)
async fn keygen_init(client: &Client, vertex: &Vertex, key_name: &str) -> Result<NewKeyResponse> {
    let response = client
        .post(format!("{}/ed25519/create?key_name={}", vertex.url, key_name))
        .header("Authorization", &vertex.api_key)
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(anyhow!("keygen_init failed: {} - {}", status, body));
    }

    let result = response.json::<NewKeyResponse>().await?;
    Ok(result)
}

/// Perform MPC key generation with a Vertex
async fn keygen(
    client: &Client,
    vertex: &Vertex,
    room_uuid: &str,
    key_id: &str,
    others_keygen_ids: Vec<String>,
) -> Result<()> {
    client
        .post(format!("{}/ed25519/keygen", vertex.url))
        .header("Authorization", &vertex.api_key)
        .json(&KeygenRequest {
            room_uuid: room_uuid.to_string(),
            key_id: key_id.to_string(),
            num_parties: N,
            threshold: T,
            others_keygen_ids,
        })
        .send()
        .await?
        .error_for_status()?;

    Ok(())
}

/// Derive the public key from a key share
async fn derive_pubkey(client: &Client, vertex: &Vertex, key_id: &str) -> Result<String> {
    let response = client
        .post(format!("{}/ed25519/derive-pubkey", vertex.url))
        .header("Authorization", &vertex.api_key)
        .json(&DerivePubKeyRequest {
            key_id: key_id.to_string(),
            derivation_path: vec![], // Empty path for master key
        })
        .send()
        .await?
        .error_for_status()?
        .json::<DerivePubKeyResponse>()
        .await?;

    Ok(response.pubkey)
}

/// Sign a message using MPC
async fn sign(
    client: &Client,
    vertex: &Vertex,
    room_uuid: &str,
    key_id: &str,
    msg_hex: &str,
) -> Result<String> {
    let response = client
        .post(format!("{}/ed25519/sign", vertex.url))
        .header("Authorization", &vertex.api_key)
        .json(&SignRequest {
            room_uuid: room_uuid.to_string(),
            key_id: key_id.to_string(),
            msg: msg_hex.to_string(),
            derivation_path: Some(vec![]), // Empty derivation path
        })
        .send()
        .await?
        .error_for_status()?
        .json::<SignResponse>()
        .await?;

    Ok(response.signature)
}

// ============================================================================
// High-Level Operations
// ============================================================================

/// Generate a new 2-of-3 MPC key across all Vertex servers
async fn generate_mpc_key(client: &Client, vertices: &[Vertex]) -> Result<KeyMetadata> {
    println!("🔑 Generating new 2-of-3 Ed25519 MPC key...");

    // Step 1: Create a room for keygen (use first vertex)
    let room_uuid = create_room(client, &vertices[0], N).await?;
    println!("   Created room: {}", room_uuid);

    // Generate a unique key name for this keygen session (same across all vertices)
    let key_name = format!("solana-mpc-key-{}", &room_uuid[..8]);

    // Step 2: Initialize keygen on all vertices (in parallel)
    let init_futures: Vec<_> = vertices
        .iter()
        .map(|v| keygen_init(client, v, &key_name))
        .collect();
    let init_results: Vec<NewKeyResponse> = join_all(init_futures)
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;

    let keygen_ids: Vec<String> = init_results.iter().map(|r| r.keygen_id.clone()).collect();
    let key_ids: Vec<String> = init_results.iter().map(|r| r.key_id.clone()).collect();

    println!("   Initialized keygen on {} vertices", vertices.len());

    // Step 3: Perform distributed keygen (in parallel)
    let keygen_futures: Vec<_> = vertices
        .iter()
        .enumerate()
        .map(|(i, v)| {
            // Each vertex needs the keygen_ids of all OTHER vertices
            let others: Vec<String> = keygen_ids
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, id)| id.clone())
                .collect();
            keygen(client, v, &room_uuid, &key_ids[i], others)
        })
        .collect();

    join_all(keygen_futures)
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;

    println!("   Completed distributed key generation");

    // Step 4: Derive public key (from any vertex)
    let public_key_hex = derive_pubkey(client, &vertices[0], &key_ids[0]).await?;
    println!("   Public key (hex): {}", public_key_hex);

    // Step 5: Convert to Solana address
    let pubkey_bytes = hex::decode(&public_key_hex)?;
    let solana_address = bs58::encode(&pubkey_bytes).into_string();
    println!("   Solana address: {}", solana_address);

    let metadata = KeyMetadata {
        key_ids,
        public_key_hex,
        solana_address,
    };

    // Persist key metadata
    fs::write(KEY_METADATA_FILE, serde_json::to_string_pretty(&metadata)?)?;
    println!("   Saved key metadata to {}", KEY_METADATA_FILE);

    Ok(metadata)
}

/// Sign a Solana transaction using MPC (using threshold number of vertices)
async fn sign_transaction(
    client: &Client,
    vertices: &[Vertex],
    key_metadata: &KeyMetadata,
    message_bytes: &[u8],
) -> Result<Signature> {
    println!("✍️  Signing transaction with MPC...");

    // We only need T (threshold) parties to sign
    let signing_vertices = &vertices[..T as usize];
    let signing_key_ids = &key_metadata.key_ids[..T as usize];

    // Create a room for signing
    let room_uuid = create_room(client, &signing_vertices[0], T).await?;
    println!("   Created signing room: {}", room_uuid);

    // Convert message to hex
    let msg_hex = hex::encode(message_bytes);

    // Sign with all threshold parties in parallel
    let sign_futures: Vec<_> = signing_vertices
        .iter()
        .zip(signing_key_ids.iter())
        .map(|(v, key_id)| sign(client, v, &room_uuid, key_id, &msg_hex))
        .collect();

    let signatures: Vec<String> = join_all(sign_futures)
        .await
        .into_iter()
        .collect::<Result<Vec<_>>>()?;

    // All parties produce the same signature
    let signature_hex = &signatures[0];
    let signature_bytes = hex::decode(signature_hex)?;

    // Convert to Solana Signature type
    let signature = Signature::try_from(signature_bytes.as_slice())
        .map_err(|_| anyhow!("Invalid signature length"))?;

    println!("   Signature: {}", signature);

    Ok(signature)
}

/// Create and sign a SOL transfer transaction
async fn transfer_sol(
    client: &Client,
    vertices: &[Vertex],
    key_metadata: &KeyMetadata,
) -> Result<String> {
    println!("\n💸 Creating SOL transfer transaction...");
    println!("   From: {}", key_metadata.solana_address);
    println!("   To: {}", RECIPIENT_ADDRESS);
    println!(
        "   Amount: {} lamports ({} SOL)",
        TRANSFER_AMOUNT_LAMPORTS,
        TRANSFER_AMOUNT_LAMPORTS as f64 / 1_000_000_000.0
    );

    // Connect to Solana devnet
    let rpc_client = RpcClient::new("https://api.devnet.solana.com");

    // Parse addresses
    let from_pubkey = Pubkey::from_str(&key_metadata.solana_address)?;
    let to_pubkey = Pubkey::from_str(RECIPIENT_ADDRESS)?;

    // Check balance
    let balance = rpc_client.get_balance(&from_pubkey)?;
    println!("   Current balance: {} lamports", balance);

    if balance < TRANSFER_AMOUNT_LAMPORTS + 5000 {
        println!("\n⚠️  Insufficient balance!");
        println!("   Please fund this address on devnet:");
        println!("   https://faucet.solana.com/?address={}", key_metadata.solana_address);
        return Err(anyhow!(
            "Insufficient balance. Need at least {} lamports, have {}",
            TRANSFER_AMOUNT_LAMPORTS + 5000,
            balance
        ));
    }

    // Create transfer instruction
    let transfer_ix = system_instruction::transfer(&from_pubkey, &to_pubkey, TRANSFER_AMOUNT_LAMPORTS);

    // Get recent blockhash
    let recent_blockhash = rpc_client.get_latest_blockhash()?;
    println!("   Recent blockhash: {}", recent_blockhash);

    // Create message with blockhash
    let message = Message::new_with_blockhash(&[transfer_ix], Some(&from_pubkey), &recent_blockhash);

    // Sign the message using MPC
    let signature = sign_transaction(client, vertices, key_metadata, &message.serialize()).await?;

    // Create signed transaction
    let mut transaction = Transaction::new_unsigned(message);
    transaction.signatures = vec![signature];

    // Verify the transaction locally
    if transaction.verify().is_err() {
        return Err(anyhow!("Transaction signature verification failed"));
    }
    println!("   ✅ Transaction signature verified locally");

    // Send transaction
    println!("   Sending transaction to devnet...");
    let tx_signature = rpc_client.send_and_confirm_transaction(&transaction)?;

    println!("\n🎉 Transaction successful!");
    println!("   Transaction ID: {}", tx_signature);
    println!(
        "   Explorer: https://explorer.solana.com/tx/{}?cluster=devnet",
        tx_signature
    );

    Ok(tx_signature.to_string())
}

// ============================================================================
// Main
// ============================================================================

fn load_vertices() -> Result<Vec<Vertex>> {
    dotenvy::dotenv().ok();

    let vertices = vec![
        Vertex {
            url: std::env::var("VERTEX_0_URL")
                .unwrap_or_else(|_| "https://vertex-demo-0.sodot.dev".to_string()),
            api_key: std::env::var("VERTEX_0_API_KEY")
                .map_err(|_| anyhow!("VERTEX_0_API_KEY not set"))?,
        },
        Vertex {
            url: std::env::var("VERTEX_1_URL")
                .unwrap_or_else(|_| "https://vertex-demo-1.sodot.dev".to_string()),
            api_key: std::env::var("VERTEX_1_API_KEY")
                .map_err(|_| anyhow!("VERTEX_1_API_KEY not set"))?,
        },
        Vertex {
            url: std::env::var("VERTEX_2_URL")
                .unwrap_or_else(|_| "https://vertex-demo-2.sodot.dev".to_string()),
            api_key: std::env::var("VERTEX_2_API_KEY")
                .map_err(|_| anyhow!("VERTEX_2_API_KEY not set"))?,
        },
    ];

    Ok(vertices)
}

fn load_key_metadata() -> Option<KeyMetadata> {
    if Path::new(KEY_METADATA_FILE).exists() {
        fs::read_to_string(KEY_METADATA_FILE)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    println!("═══════════════════════════════════════════════════════════════");
    println!("       Sodot MPC Solana Example - 2-of-3 Ed25519 Threshold");
    println!("═══════════════════════════════════════════════════════════════\n");

    // Load Vertex configuration
    let vertices = load_vertices()?;
    println!("✅ Loaded {} Vertex servers configuration", vertices.len());

    // Create HTTP client
    let client = Client::new();

    // Load or generate key
    let key_metadata = match load_key_metadata() {
        Some(metadata) => {
            println!("✅ Loaded existing key from {}", KEY_METADATA_FILE);
            println!("   Solana address: {}", metadata.solana_address);
            metadata
        }
        None => generate_mpc_key(&client, &vertices).await?,
    };

    // Sign and send a SOL transfer
    match transfer_sol(&client, &vertices, &key_metadata).await {
        Ok(_) => println!("\n✅ Example completed successfully!"),
        Err(e) => {
            println!("\n⚠️  Transfer failed: {}", e);
            println!("\n   The MPC key was generated successfully.");
            println!("   To complete the demo, fund the address and run again.");
        }
    }

    Ok(())
}
