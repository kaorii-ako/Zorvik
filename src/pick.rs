/// One downloadable model build. llama-server fetches it itself via `-hf repo:quant`.
pub struct Model {
    pub name: &'static str,
    pub hf: &'static str,
    pub weights_mib: u64,
    /// KV cache per token at f16, KiB.
    /// shortcut: hand estimates from model configs; read GGUF metadata if picks prove wrong on new models.
    pub kv_f16_kib: u64,
}

/// Coding models that fit 16 GB, best first (sources and numbers in HANDOFF.md).
pub const CATALOG: &[Model] = &[
    Model {
        name: "Qwen3.6-35B-A3B UD-IQ3_XXS",
        hf: "unsloth/Qwen3.6-35B-A3B-GGUF:UD-IQ3_XXS",
        weights_mib: 13_200,
        kv_f16_kib: 20,
    },
    Model {
        name: "gpt-oss-20b MXFP4",
        hf: "ggml-org/gpt-oss-20b-GGUF",
        weights_mib: 12_400,
        kv_f16_kib: 24,
    },
    Model {
        name: "Qwen3.8-27B UD-IQ3_XXS",
        hf: "unsloth/Qwen3.8-27B-GGUF:UD-IQ3_XXS",
        weights_mib: 11_200,
        kv_f16_kib: 64,
    },
    Model {
        name: "Qwen3-4B-Instruct-2507 Q4_K_M",
        hf: "unsloth/Qwen3-4B-Instruct-2507-GGUF:Q4_K_M",
        weights_mib: 2_500,
        kv_f16_kib: 144,
    },
];

pub struct Choice {
    pub model: &'static Model,
    pub ctx: u32,
    pub why: String,
}

/// Bytes per element relative to f16, x1000 (q8_0 = 34 bytes / 32 elems, q4_0 = 18 / 32).
fn kv_scale_milli(kv_type: &str) -> u64 {
    match kv_type {
        "q8_0" => 531,
        "q4_0" => 281,
        _ => 1000,
    }
}

const CTXS: &[u32] = &[131072, 65536, 49152, 32768, 16384, 8192];

/// First catalog model whose weights + KV at the largest context fit in free VRAM minus headroom.
pub fn pick(
    free_mib: u64,
    headroom_mib: u64,
    kv_type: &str,
    min_ctx: u32,
    ctx: Option<u32>,
) -> Option<Choice> {
    let budget = free_mib.saturating_sub(headroom_mib);
    for m in CATALOG {
        let kv_mib = |c: u32| c as u64 * m.kv_f16_kib * kv_scale_milli(kv_type) / 1000 / 1024;
        let fits = |c: u32| m.weights_mib + kv_mib(c) <= budget;
        let chosen = match ctx {
            Some(c) => fits(c).then_some(c),
            None => CTXS.iter().copied().find(|&c| c >= min_ctx && fits(c)),
        };
        if let Some(c) = chosen {
            let why = format!(
                "{free_mib} MiB free - {headroom_mib} headroom; weights {} + KV {} ({kv_type}, ctx {c}) = {} MiB; higher-ranked models did not fit",
                m.weights_mib,
                kv_mib(c),
                m.weights_mib + kv_mib(c)
            );
            return Some(Choice {
                model: m,
                ctx: c,
                why,
            });
        }
    }
    None
}

#[test]
fn picks_by_vram() {
    let c = pick(16_000, 1024, "q8_0", 32768, None).unwrap();
    assert_eq!(
        (c.model.name, c.ctx),
        ("Qwen3.6-35B-A3B UD-IQ3_XXS", 131072)
    );
    // 13 GB free: top pick too big at 32K, falls through.
    assert_eq!(
        pick(13_500, 1024, "q8_0", 32768, None).unwrap().model.name,
        "Qwen3.8-27B UD-IQ3_XXS"
    );
    assert_eq!(
        pick(6_000, 1024, "q8_0", 32768, None).unwrap().model.name,
        "Qwen3-4B-Instruct-2507 Q4_K_M"
    );
    assert!(pick(2_000, 1024, "q8_0", 32768, None).is_none());
}
