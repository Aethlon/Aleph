use twox_hash::XxHash64;
use std::hash::Hasher;

#[derive(Debug, Clone)]
pub struct MerkleNode {
    pub hash: String,
    pub node_kind: String,
    pub children: Vec<MerkleNode>,
}

pub struct MerkleTreeBuilder;

impl MerkleTreeBuilder {
    pub fn compute_ast_hash(node_kind: &str, text: &str, child_hashes: &[String]) -> String {
        let mut hasher = XxHash64::default();
        hasher.write(node_kind.as_bytes());
        hasher.write(text.as_bytes());
        for ch in child_hashes {
            hasher.write(ch.as_bytes());
        }
        format!("{:016x}", hasher.finish())
    }

    pub fn compute_directory_root(file_hashes: &[(&str, &str)]) -> String {
        let mut hasher = XxHash64::default();
        let mut sorted = file_hashes.to_vec();
        sorted.sort_by_key(|(path, _)| *path);

        for (path, hash) in sorted {
            hasher.write(path.as_bytes());
            hasher.write(hash.as_bytes());
        }
        format!("{:016x}", hasher.finish())
    }
}
