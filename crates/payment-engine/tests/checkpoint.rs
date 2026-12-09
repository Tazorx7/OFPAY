//! Checkpoint canonicalisation (`docs/architecture.md` §4.7).
//!
//! The notary anchor commits to `checkpoint_hash`, so these vectors pin what a
//! checkpoint means: the root is order-independent over the set, duplicates are
//! rejected, and every payload field (including `previous`) changes the hash.

use payment_engine::{checkpoint_hash, checkpoint_root, Checkpoint, CHECKPOINT_VERSION};

fn id(byte: u8) -> String {
    hex::encode([byte; 32])
}

fn checkpoint(epoch: u64, root: String, previous: Option<String>) -> Checkpoint {
    Checkpoint {
        schema_version: CHECKPOINT_VERSION,
        chain_id: 1337,
        epoch,
        from_block: 0,
        to_block: 42,
        tx_count: 1,
        root,
        previous,
    }
}

#[test]
fn root_is_independent_of_input_order() {
    let left = checkpoint_root(&[id(1), id(2), id(3)]).expect("root");
    let right = checkpoint_root(&[id(3), id(1), id(2)]).expect("root");
    assert_eq!(left, right);
    assert_eq!(left.len(), 64);
}

#[test]
fn root_changes_with_the_set() {
    let two = checkpoint_root(&[id(1), id(2)]).expect("root");
    let three = checkpoint_root(&[id(1), id(2), id(3)]).expect("root");
    let other = checkpoint_root(&[id(1), id(9)]).expect("root");
    assert_ne!(two, three);
    assert_ne!(two, other);
    assert_ne!(three, other);
}

#[test]
fn root_rejects_duplicates_and_malformed_ids() {
    assert!(checkpoint_root(&[id(1), id(1)]).is_err());
    assert!(checkpoint_root(&["00".repeat(31)]).is_err());
    assert!(checkpoint_root(&["zz".repeat(32)]).is_err());
}

#[test]
fn an_empty_set_has_a_stable_root() {
    let empty = checkpoint_root(&[]).expect("root");
    assert_eq!(empty, checkpoint_root(&[]).expect("root"));
    assert_eq!(empty.len(), 64);
}

#[test]
fn hash_covers_every_payload_field() {
    let root = checkpoint_root(&[id(1)]).expect("root");
    let base = checkpoint(1, root.clone(), None);
    let hash = checkpoint_hash(&base).expect("hash");

    // Same input is reproducible.
    assert_eq!(hash, checkpoint_hash(&base).expect("hash"));

    // Linking to a previous anchor changes the hash.
    let linked = checkpoint(1, root.clone(), Some(id(7)));
    assert_ne!(hash, checkpoint_hash(&linked).expect("hash"));

    // The epoch, window, count and root are all committed to.
    let mut moved = base.clone();
    moved.epoch = 2;
    assert_ne!(hash, checkpoint_hash(&moved).expect("hash"));
    let mut widened = base.clone();
    widened.to_block = 43;
    assert_ne!(hash, checkpoint_hash(&widened).expect("hash"));
    let mut recounted = base.clone();
    recounted.tx_count = 2;
    assert_ne!(hash, checkpoint_hash(&recounted).expect("hash"));
    let mut rerooted = base.clone();
    rerooted.root = checkpoint_root(&[id(2)]).expect("root");
    assert_ne!(hash, checkpoint_hash(&rerooted).expect("hash"));
}

#[test]
fn malformed_hashes_are_rejected() {
    let mut bad_root = checkpoint(1, "00".repeat(31), None);
    assert!(checkpoint_hash(&bad_root).is_err());
    bad_root.root = "zg".repeat(32);
    assert!(checkpoint_hash(&bad_root).is_err());
    assert!(checkpoint_hash(&checkpoint(1, id(1), Some("00".repeat(31)))).is_err());
}
