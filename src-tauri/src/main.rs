#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Linux (WebKitGTK): hardware video decoders are a problem inside the webview on hybrid laptops:
    // NVDEC wakes the dGPU and can freeze it, VA-API frames are shown GREEN (zero-copy DMA-BUF import).
    // Generated clips are small, so the CPU decoders (libav) are used. Only if the user has not set the variable.
    #[cfg(target_os = "linux")]
    if std::env::var_os("GST_PLUGIN_FEATURE_RANK").is_none() {
        std::env::set_var(
            "GST_PLUGIN_FEATURE_RANK",
            "nvh264dec:0,nvh265dec:0,nvh264sldec:0,nvh265sldec:0,nvav1dec:0,nvvp8dec:0,nvvp9dec:0,\
             nvmpeg2videodec:0,nvmpeg4videodec:0,nvjpegdec:0,nvh264stateless:0,nvh265stateless:0,\
             vah264dec:0,vah265dec:0,vaav1dec:0,vavp8dec:0,vavp9dec:0,vampeg2dec:0,vajpegdec:0,vavc1dec:0,\
             vaapih264dec:0,vaapih265dec:0,vaapiav1dec:0,vaapivp8dec:0,vaapivp9dec:0,vaapimpeg2dec:0,vaapidecodebin:0,\
             vulkanh264dec:0,vulkanh265dec:0",
        );
    }
    colab_ai_server_lib::run()
}
