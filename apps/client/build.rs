use std::{env, fs, path::PathBuf};

use naga::{ShaderStage, back::spv, front::wgsl, valid};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const SHADER: &str = "shaders/scene.wgsl";
    println!("cargo:rerun-if-changed={SHADER}");

    let source = fs::read_to_string(SHADER)?;
    let module = wgsl::parse_str(&source).map_err(|error| error.emit_to_string(&source))?;
    let info = valid::Validator::new(
        valid::ValidationFlags::all(),
        valid::Capabilities::PUSH_CONSTANT,
    )
    .validate(&module)
    .map_err(|error| error.emit_to_string(&source))?;
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?);
    let mut options = spv::Options::default();
    options
        .flags
        .remove(spv::WriterFlags::ADJUST_COORDINATE_SPACE);

    for (shader_stage, entry_point, output) in [
        (ShaderStage::Vertex, "vs_world", "world.vert.spv"),
        (ShaderStage::Fragment, "fs_world", "world.frag.spv"),
        (ShaderStage::Vertex, "vs_hud", "hud.vert.spv"),
        (ShaderStage::Fragment, "fs_hud", "hud.frag.spv"),
    ] {
        let pipeline = spv::PipelineOptions {
            shader_stage,
            entry_point: entry_point.to_owned(),
        };
        let words = spv::write_vec(&module, &info, &options, Some(&pipeline))?;
        let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        fs::write(out_dir.join(output), bytes)?;
    }
    Ok(())
}
