Pod::Spec.new do |s|
  s.name             = 'rune_gl_texture'
  s.version          = '0.1.0'
  s.summary          = 'Native OpenGL texture plugin for Rune visualizer rendering on macOS.'
  s.description      = <<-DESC
Renders Rune visualizer scenes into double-buffered IOSurface-backed CVPixelBuffers
using macOS OpenGL 3.2 Core Profile (CGL) and exposes them zero-copy to FlutterMacOS.
                       DESC
  s.homepage         = 'https://github.com/Losses/rune'
  s.license          = { :type => 'MPL-2.0' }
  s.author           = { 'Rune Contributors' => 'dev@not.ci' }

  s.source           = { :path => '.' }
  s.source_files     = 'Classes/**/*.{h,m,mm,cc}'
  s.public_header_files = 'Classes/RuneGlTexturePlugin.h'

  s.dependency 'FlutterMacOS'
  s.platform         = :osx, '12.0'

  s.frameworks       = 'OpenGL', 'IOSurface', 'CoreVideo', 'CoreFoundation', 'Foundation'
  s.libraries        = 'c++'

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'CLANG_CXX_LANGUAGE_STANDARD' => 'c++17',
    'CLANG_CXX_LIBRARY' => 'libc++',
    'OTHER_CPLUSPLUSFLAGS' => '$(inherited) -Wall -Wextra -Werror -Wno-deprecated-declarations',
    'OTHER_LDFLAGS' => '$(inherited) -framework FlutterMacOS',
    'GCC_PREPROCESSOR_DEFINITIONS' => '$(inherited) GL_SILENCE_DEPRECATION=1'
  }
end
