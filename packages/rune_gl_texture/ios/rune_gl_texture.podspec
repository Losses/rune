Pod::Spec.new do |s|
  s.name             = 'rune_gl_texture'
  s.version          = '0.1.0'
  s.summary          = 'Native OpenGL ES texture plugin for Rune visualizer rendering on iOS.'
  s.description      = <<-DESC
Renders Rune visualizer scenes into double-buffered IOSurface-backed CVPixelBuffers
using an OpenGL ES 3.0 (EAGL) context and exposes them zero-copy to Flutter.
                       DESC
  s.homepage         = 'https://github.com/Losses/rune'
  s.license          = { :type => 'MPL-2.0' }
  s.author           = { 'Rune Contributors' => 'dev@not.ci' }

  s.source           = { :path => '.' }
  s.source_files     = 'Classes/**/*.{h,m,mm}'
  s.public_header_files = 'Classes/RuneGlTexturePlugin.h'

  s.dependency 'Flutter'
  s.platform         = :ios, '15.0'

  s.frameworks       = 'OpenGLES', 'CoreVideo', 'CoreFoundation', 'Foundation', 'UIKit'
  s.libraries        = 'c++'

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'CLANG_CXX_LANGUAGE_STANDARD' => 'c++17',
    'CLANG_CXX_LIBRARY' => 'libc++',
    'OTHER_CPLUSPLUSFLAGS' => '$(inherited) -Wall -Wextra -Werror -Wno-deprecated-declarations',
    'GCC_PREPROCESSOR_DEFINITIONS' => '$(inherited) GLES_SILENCE_DEPRECATION=1'
  }
end
