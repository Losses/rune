/// The argument that launches Rune as a silent shader warmup: no window, no
/// tray, no Rust hub. It compiles the visualizer's shaders into the GPU's
/// disk cache (ANGLE/D3D11 on Windows) and exits, so the first visualizer
/// frame after an install does not stutter.
const warmupShadersArgument = '--warmup-shaders';

/// Whether the app was launched to warm shaders and exit.
bool warmupShadersAtLaunch(List<String> arguments) =>
    arguments.contains(warmupShadersArgument);