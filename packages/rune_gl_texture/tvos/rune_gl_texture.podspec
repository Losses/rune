Pod::Spec.new do |s|
  s.name             = 'rune_gl_texture'
  s.version          = '0.1.0'
  s.summary          = 'Native OpenGL ES texture plugin for Rune visualizer rendering on tvOS.'
  s.description      = <<-DESC
Builds the iOS implementation of the Rune visualizer texture for tvOS: an
OpenGL ES 3.0 (EAGL) context that renders into double-buffered
IOSurface-backed CVPixelBuffers and exposes them to Flutter.
                       DESC
  s.homepage         = 'https://github.com/Losses/rune'
  s.license          = { :type => 'MPL-2.0' }
  s.author           = { 'Rune Contributors' => 'dev@not.ci' }

  s.source           = { :path => '.' }
  s.source_files     = 'Classes/**/*.{h,m,mm}'
  s.public_header_files = 'Classes/RuneGlTexturePlugin.h'

  s.platform         = :tvos, '15.0'

  s.frameworks       = 'OpenGLES', 'CoreVideo', 'CoreFoundation', 'Foundation', 'UIKit'
  s.libraries        = 'c++'

  # The Flutter pod does not declare tvOS support, so depending on it breaks
  # `pod install`. Flutter.framework is found through the search path the host
  # app's Flutter directory provides.
  s.xcconfig = {
    'FRAMEWORK_SEARCH_PATHS' => '"${PODS_ROOT}/../Flutter"'
  }

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'CLANG_CXX_LANGUAGE_STANDARD' => 'c++17',
    'CLANG_CXX_LIBRARY' => 'libc++',
    # The sources in Classes include the iOS implementation from here.
    'HEADER_SEARCH_PATHS' => '$(inherited) "${PODS_TARGET_SRCROOT}/../ios/Classes"',
    # Objective-C++ is compiled without Clang modules, so importing
    # Flutter.h does not link the framework the way it does for Swift plugins.
    'OTHER_LDFLAGS' => '$(inherited) -framework Flutter',
    'OTHER_CPLUSPLUSFLAGS' => '$(inherited) -Wall -Wextra -Werror -Wno-deprecated-declarations',
    'GCC_PREPROCESSOR_DEFINITIONS' => '$(inherited) GLES_SILENCE_DEPRECATION=1',
    # Debug builds also carry the visualizer feasibility probes.
    'GCC_PREPROCESSOR_DEFINITIONS[config=Debug]' => '$(inherited) GLES_SILENCE_DEPRECATION=1 RUNE_GL_TVOS_PROBES=1'
  }
end
