#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'open3'
require 'optparse'

module TiffPackager
  ROOT = File.expand_path('..', __dir__).freeze
  VERSION = '4.7.2'
  SONAME_FULL = 'libtiff.so.6.3.0'
  SONAME_MAJOR = 'libtiff.so.6'
  SONAME_LINK = 'libtiff.so'
  STATIC_NAME = 'libtiff.a'
  CXX_SONAME_FULL = 'libtiffxx.so.6.3.0'
  CXX_SONAME_MAJOR = 'libtiffxx.so.6'
  CXX_SONAME_LINK = 'libtiffxx.so'
  CXX_STATIC_NAME = 'libtiffxx.a'
  CXX_SRC = File.join(ROOT, 'crates/tiff-ffi/cxx/tif_stream.cpp').freeze
  CXX_MAP = File.join(ROOT, 'crates/tiff-ffi/cxx/libtiffxx.map').freeze
  HEADERS = %w[tiff.h tiffio.h tiffio.hxx tiffvers.h tiffconf.h].freeze

  PKG_CONFIG_TEMPLATE = <<~PC.freeze
    prefix=${pcfiledir}/../..
    exec_prefix=${prefix}
    libdir=${prefix}/lib
    includedir=${prefix}/include

    Name: libtiff
    Description: Tag Image File Format (TIFF) library (memory-safe Rust implementation).
    Version: #{VERSION}
    Libs: -L${libdir} -ltiff
    Libs.private: -lm -lpthread -ldl
    Cflags: -I${includedir}
  PC

  CMAKE_CONFIG_TEMPLATE = <<~CMAKE.freeze
    if(DEFINED TIFF_CONFIG_INCLUDED)
      return()
    endif()
    set(TIFF_CONFIG_INCLUDED TRUE)

    get_filename_component(_tiff_prefix "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)
    set(TIFF_INCLUDE_DIR "${_tiff_prefix}/include")
    set(TIFF_INCLUDE_DIRS "${TIFF_INCLUDE_DIR}")
    set(TIFF_LIBRARY "${_tiff_prefix}/lib/#{SONAME_MAJOR}")
    set(TIFF_LIBRARIES TIFF::TIFF)
    set(TIFF_VERSION_STRING "#{VERSION}")
    set(TIFF_FOUND TRUE)

    if(NOT TARGET TIFF::TIFF)
      add_library(TIFF::TIFF SHARED IMPORTED)
      set_target_properties(TIFF::TIFF PROPERTIES
        IMPORTED_LOCATION "${_tiff_prefix}/lib/#{SONAME_FULL}"
        IMPORTED_SONAME "#{SONAME_MAJOR}"
        INTERFACE_INCLUDE_DIRECTORIES "${TIFF_INCLUDE_DIRS}"
      )
    endif()
    if(NOT TARGET TIFF::CXX AND EXISTS "${_tiff_prefix}/lib/#{CXX_SONAME_FULL}")
      add_library(TIFF::CXX SHARED IMPORTED)
      set_target_properties(TIFF::CXX PROPERTIES
        IMPORTED_LOCATION "${_tiff_prefix}/lib/#{CXX_SONAME_FULL}"
        IMPORTED_SONAME "#{CXX_SONAME_MAJOR}"
        INTERFACE_INCLUDE_DIRECTORIES "${TIFF_INCLUDE_DIRS}"
        INTERFACE_LINK_LIBRARIES "TIFF::TIFF"
      )
    endif()
    unset(_tiff_prefix)
  CMAKE

  CMAKE_VERSION_TEMPLATE = <<~CMAKE_VER.freeze
    set(PACKAGE_VERSION "#{VERSION}")
    if(PACKAGE_VERSION VERSION_LESS PACKAGE_FIND_VERSION)
      set(PACKAGE_VERSION_COMPATIBLE FALSE)
    else()
      set(PACKAGE_VERSION_COMPATIBLE TRUE)
      if(PACKAGE_FIND_VERSION STREQUAL PACKAGE_VERSION)
        set(PACKAGE_VERSION_EXACT TRUE)
      endif()
    endif()
  CMAKE_VER

  module_function

  def parse_options(argv)
    options = {
      prefix: File.join(ROOT, 'target/stage'),
      skip_build: false,
      strip: true,
      deb: false
    }

    OptionParser.new do |opts|
      opts.banner = 'Usage: ruby tools/package.rb [options]'
      opts.on('--prefix PATH', 'Staging prefix directory') { |v| options[:prefix] = File.expand_path(v) }
      opts.on('--skip-build', 'Stage existing target/release binaries without rebuilding') { options[:skip_build] = true }
      opts.on('--[no-]strip', 'Strip debug info in staged libs (default: strip)') { |v| options[:strip] = v }
      opts.on('--deb', "Also build libtiff-rs_#{VERSION}_amd64.deb alongside prefix") { options[:deb] = true }
    end.parse!(argv)

    options
  end

  def run!(*cmd)
    out, st = Open3.capture2e(*cmd, chdir: ROOT)
    return out if st.success?

    abort("Command failed (#{cmd.join(' ')}):\n#{out}")
  end

  def stage_shared_library(libdir, strip_bins)
    src_so = File.join(ROOT, 'target/release', SONAME_LINK)
    abort("Missing #{src_so}") unless File.exist?(src_so)

    dst_so = File.join(libdir, SONAME_FULL)
    FileUtils.cp(src_so, dst_so)
    File.chmod(0o755, dst_so)
    run!('strip', '--strip-unneeded', dst_so) if strip_bins

    FileUtils.ln_sf(SONAME_FULL, File.join(libdir, SONAME_MAJOR))
    FileUtils.ln_sf(SONAME_MAJOR, File.join(libdir, SONAME_LINK))
    dst_so
  end

  def stage_static_library(libdir, strip_bins)
    src_a = File.join(ROOT, 'target/release', STATIC_NAME)
    abort("Missing #{src_a}") unless File.exist?(src_a)

    dst_a = File.join(libdir, STATIC_NAME)
    FileUtils.cp(src_a, dst_a)
    File.chmod(0o644, dst_a)
    run!('strip', '-g', dst_a) if strip_bins
    dst_a
  end

  def stage_cxx_libraries(libdir, incdir, strip_bins)
    dst_so = File.join(libdir, CXX_SONAME_FULL)
    run!('g++', '-O2', '-Wall', '-Wextra', '-fPIC', '-shared',
         "-I#{incdir}", "-Wl,-soname,#{CXX_SONAME_MAJOR}",
         "-Wl,--version-script=#{CXX_MAP}", '-Wl,-z,relro,-z,now',
         CXX_SRC, "-L#{libdir}", '-ltiff', '-o', dst_so)
    File.chmod(0o755, dst_so)
    run!('strip', '--strip-unneeded', dst_so) if strip_bins
    FileUtils.ln_sf(CXX_SONAME_FULL, File.join(libdir, CXX_SONAME_MAJOR))
    FileUtils.ln_sf(CXX_SONAME_MAJOR, File.join(libdir, CXX_SONAME_LINK))

    dst_a = File.join(libdir, CXX_STATIC_NAME)
    obj = File.join(libdir, 'tif_stream.o')
    begin
      run!('g++', '-O2', '-Wall', '-Wextra', '-fPIC', "-I#{incdir}", '-c', CXX_SRC, '-o', obj)
      FileUtils.rm_f(dst_a)
      run!('ar', 'rcs', dst_a, obj)
      File.chmod(0o644, dst_a)
      run!('strip', '-g', dst_a) if strip_bins
    ensure
      FileUtils.rm_f(obj)
    end
    [dst_so, dst_a]
  end

  def stage_headers(incdir)
    HEADERS.each do |name|
      src = File.join(ROOT, 'include', name)
      abort("Missing header #{src}") unless File.exist?(src)

      dst = File.join(incdir, name)
      FileUtils.cp(src, dst)
      File.chmod(0o644, dst)
    end
  end

  def stage_metadata(libdir)
    pc_dir = File.join(libdir, 'pkgconfig')
    cmake_dir = File.join(libdir, 'cmake/tiff')
    FileUtils.mkdir_p([pc_dir, cmake_dir])

    File.write(File.join(pc_dir, 'libtiff-4.pc'), PKG_CONFIG_TEMPLATE)
    File.write(File.join(cmake_dir, 'tiff-config.cmake'), CMAKE_CONFIG_TEMPLATE)
    File.write(File.join(cmake_dir, 'tiff-config-version.cmake'), CMAKE_VERSION_TEMPLATE)
  end

  def execute(argv = ARGV)
    opts = parse_options(argv)
    prefix = opts[:prefix]
    libdir = File.join(prefix, 'lib')
    incdir = File.join(prefix, 'include')
    FileUtils.mkdir_p([libdir, incdir])

    run!('cargo', 'build', '--release', '--offline') unless opts[:skip_build]
    so_path = stage_shared_library(libdir, opts[:strip])

    unless opts[:skip_build]
      run!('cargo', 'rustc', '--release', '--offline', '-p', 'tiff-ffi',
           '--features', 'no-symver', '--crate-type', 'staticlib')
    end
    a_path = stage_static_library(libdir, opts[:strip])

    stage_headers(incdir)
    cxx_so, cxx_a = stage_cxx_libraries(libdir, incdir, opts[:strip])
    stage_metadata(libdir)

    puts "Staged prefix=#{prefix}"
    puts "  shared: #{so_path} (#{File.size(so_path)} bytes)"
    puts "  static: #{a_path} (#{File.size(a_path)} bytes)"
    puts "  cxx_shared: #{cxx_so} (#{File.size(cxx_so)} bytes)"
    puts "  cxx_static: #{cxx_a} (#{File.size(cxx_a)} bytes)"
    puts "  headers: #{HEADERS.size} files in #{incdir}"
    puts "  pkgconfig: #{File.join(libdir, 'pkgconfig/libtiff-4.pc')}"
    puts "  cmake: #{File.join(libdir, 'cmake/tiff/tiff-config.cmake')}"
    build_deb(prefix) if opts[:deb]
  end

  def build_deb(prefix)
    deb_root = File.join(File.dirname(prefix), '_deb_pkg_root')
    deb_out = File.join(File.dirname(prefix), "libtiff-rs_#{VERSION}_amd64.deb")
    multi_lib = File.join(deb_root, 'usr/lib/x86_64-linux-gnu')
    multi_inc = File.join(deb_root, 'usr/include/x86_64-linux-gnu')
    debian_dir = File.join(deb_root, 'DEBIAN')
    begin
      FileUtils.rm_rf(deb_root)
      FileUtils.mkdir_p([multi_lib, multi_inc, debian_dir])
      File.chmod(0o755, deb_root, debian_dir)
      FileUtils.cp_r(File.join(prefix, 'lib/.'), multi_lib, preserve: true)
      FileUtils.cp_r(File.join(prefix, 'include/.'), multi_inc, preserve: true)
      control = <<~CTL
        Package: libtiff-rs
        Version: #{VERSION}
        Section: libs
        Priority: optional
        Architecture: amd64
        Maintainer: libtiff-rs builders <noreply@localhost>
        Provides: libtiff6 (= #{VERSION}-1), libtiffxx6 (= #{VERSION}-1), libtiff-dev (= #{VERSION}-1)
        Description: Memory-safe Rust drop-in replacement for libtiff.so.6 and libtiffxx.so.6
      CTL
      control_path = File.join(debian_dir, 'control')
      File.write(control_path, control)
      File.chmod(0o644, control_path)
      run!('dpkg-deb', '--build', '--root-owner-group', deb_root, deb_out)
      puts "  deb: #{deb_out} (#{File.size(deb_out)} bytes)"
    ensure
      FileUtils.rm_rf(deb_root)
    end
  end
end

TiffPackager.execute if $PROGRAM_NAME == __FILE__
