#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'open3'

module R10DownstreamVerify
  ROOT = File.expand_path('..', __dir__).freeze
  STAGE = '/tmp/sariel/libtiff/pkg_stage' # tmp-exempt: isolated staging directory
  WORK = '/tmp/sariel/libtiff/r10_downstream' # tmp-exempt: isolated test scratch directory
  RUST_SO = '/tmp/sariel/libtiff/libtiff.so.6' # tmp-exempt: preload target symlink

  TIF_CONFIG_H = <<~H
    #pragma once
    #define HAVE_UNISTD_H 1
    #define HAVE_GETOPT 1
    #define SIZEOF_SIZE_T 8
    #define TIFF_SSIZE_FORMAT "zd"
    #define TIFF_SIZE_FORMAT "zu"
    #define TIFF_UINT64_FORMAT "lu"
    #define TIFF_INT64_FORMAT "ld"
  H

  PILLOW_SUITE_PY = <<~PY
    import hashlib, io, os, sys
    from PIL import Image, ImageSequence

    out_dir = sys.argv[1]
    tag = sys.argv[2]
    results = []

    def hash_img(im):
        h = hashlib.sha256()
        for frame in ImageSequence.Iterator(im):
            h.update(f"{frame.mode}:{frame.size}".encode())
            h.update(frame.tobytes())
        return h.hexdigest()[:16]

    specs = [
        ("rgb_lzw", "RGB", (320, 240), "tiff_lzw", {}),
        ("rgb_deflate", "RGB", (320, 240), "tiff_adobe_deflate", {}),
        ("rgba_packbits", "RGBA", (257, 193), "packbits", {}),
        ("gray_raw", "L", (512, 512), "raw", {}),
        ("bw_g4", "1", (640, 480), "group4", {}),
    ]
    for name, mode, (w, h), comp, extra in specs:
        im = Image.new(mode, (w, h))
        px = im.load()
        for y in range(h):
            for x in range(w):
                if mode == "RGB":
                    px[x, y] = ((x * 5 + y) % 256, (y * 3) % 256, (x ^ y) % 256)
                elif mode == "RGBA":
                    px[x, y] = (x % 256, y % 256, (x + y) % 256, (x * 7) % 256)
                elif mode == "L":
                    px[x, y] = (x * 11 + y * 13) % 256
                else:
                    px[x, y] = 1 if ((x // 8 + y // 8) % 2 == 0) else 0
        p = os.path.join(out_dir, f"{tag}_{name}.tif")
        im.save(p, format="TIFF", compression=comp, **extra)
        with Image.open(p) as reloaded:
            results.append(f"{name}={hash_img(reloaded)}")

    # Multi-page TIFF roundtrip
    f1 = Image.new("RGB", (128, 96), (12, 34, 56))
    f2 = Image.new("RGB", (128, 96), (200, 150, 75))
    mp = os.path.join(out_dir, f"{tag}_multipage.tif")
    f1.save(mp, format="TIFF", save_all=True, append_images=[f2], compression="tiff_lzw")
    with Image.open(mp) as reloaded:
        results.append(f"multipage={reloaded.n_frames}:{hash_img(reloaded)}")

    # Cross-decode existing large 2048x2048 benchmark images if present
    for bench in ("bench_lzw.tif", "bench_deflate.tif", "bench_jpeg_tiled.tif"):
        bp = os.path.join("/tmp/sariel/libtiff/r3_perf", bench)
        if os.path.exists(bp):
            with Image.open(bp) as bim:
                results.append(f"{bench}={bim.mode}:{bim.size}:{len(bim.tobytes())}")

    print("|".join(results))
  PY

  PDF_GEN_PY = <<~'PY'
    import sys
    out = sys.argv[1]
    body = b"BT /F1 24 Tf 72 720 Td (libtiff-rs Poppler Multi-Page Test Page 1) Tj ET"
    objs = [
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>\nendobj\n",
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>\nendobj\n",
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
        b"5 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 7 0 R >>\nendobj\n",
        f"6 0 obj\n<< /Length {len(body)} >>\nstream\n".encode() + body + b"\nendstream\nendobj\n",
        f"7 0 obj\n<< /Length {len(body)} >>\nstream\n".encode() + body + b"\nendstream\nendobj\n",
    ]
    buf = bytearray(b"%PDF-1.4\n")
    offs = []
    for o in objs:
        offs.append(len(buf))
        buf.extend(o)
    xref = len(buf)
    buf.extend(f"xref\n0 {len(objs)+1}\n0000000000 65535 f \n".encode())
    for off in offs:
        buf.extend(f"{off:010d} 00000 n \n".encode())
    buf.extend(f"trailer\n<< /Size {len(objs)+1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    with open(out, "wb") as f:
        f.write(buf)
  PY

  module_function

  def run!(cmd, env: {}, chdir: WORK)
    out, err, st = Open3.capture3(env, *cmd, chdir: chdir)
    return [out, err] if st.success?

    abort("Command failed (#{cmd.join(' ')}):\nSTDOUT:\n#{out}\nSTDERR:\n#{err}")
  end

  def env_for(mode)
    case mode
    when :sys
      { 'LD_PRELOAD' => '', 'LIBTIFF_RS_THREADS' => nil }
    when :rust_1t
      { 'LD_PRELOAD' => RUST_SO, 'LIBTIFF_RS_THREADS' => '1' }
    when :rust_auto
      { 'LD_PRELOAD' => RUST_SO, 'LIBTIFF_RS_THREADS' => 'auto' }
    end
  end

  def compile_upstream_tools
    tools_dir = File.join(ROOT, 'upstream/libtiff/tools')
    inc_lib = File.join(ROOT, 'upstream/libtiff/libtiff')
    inc_port = File.join(ROOT, 'upstream/libtiff/port')
    stage_inc = File.join(STAGE, 'include')
    stage_lib = File.join(STAGE, 'lib')

    File.write(File.join(WORK, 'libport_config.h'), "#pragma once\n")
    File.write(File.join(WORK, 'tif_config.h'), TIF_CONFIG_H)
    common = File.join(tools_dir, 'tiff_tools.c')

    %w[tiffinfo tiffcp tiffset tiff2rgba].each do |tool|
      src = File.join(tools_dir, "#{tool}.c")
      bin = File.join(WORK, tool)
      run!(['gcc', '-O2', "-I#{WORK}", "-I#{stage_inc}", "-I#{inc_lib}", "-I#{inc_port}",
            src, common, "-L#{stage_lib}", '-ltiff', "-Wl,-rpath,#{stage_lib}", '-lm', '-o', bin])
    end
  end

  def verify_upstream_tools_modes
    compile_upstream_tools
    src = File.join(ROOT, 'upstream/libtiff/test/images/rgb-3c-8b.tiff')
    %w[1 auto].each do |tmode|
      env = { 'LIBTIFF_RS_THREADS' => tmode }
      cp_out = File.join(WORK, "tools_#{tmode}.tif")
      rgba_out = File.join(WORK, "tools_rgba_#{tmode}.tif")
      run!([File.join(WORK, 'tiffcp'), '-c', 'lzw', '-t', src, cp_out], env: env)
      run!([File.join(WORK, 'tiffset'), '-s', 'ImageDescription', "R10-#{tmode}", cp_out], env: env)
      info_out, = run!([File.join(WORK, 'tiffinfo'), '-D', cp_out], env: env)
      abort("tiffinfo missing ImageDescription in mode=#{tmode}") unless info_out.include?("R10-#{tmode}")

      run!([File.join(WORK, 'tiff2rgba'), '-c', 'zip', cp_out, rgba_out], env: env)
      rgba_info, = run!([File.join(WORK, 'tiffinfo'), rgba_out], env: env)
      abort("tiff2rgba unexpected samples in mode=#{tmode}") unless rgba_info.include?('SamplesPerPixel: 4')
    end
    puts 'downstream_upstream_tools: ok=true tools=tiffinfo,tiffcp,tiffset,tiff2rgba modes=1,auto'
  end

  def verify_pillow_modes
    py_script = File.join(WORK, 'pillow_suite.py')
    File.write(py_script, PILLOW_SUITE_PY)
    outputs = %i[sys rust_1t rust_auto].map do |mode|
      out, = run!(['python3', py_script, WORK, mode.to_s], env: env_for(mode))
      out.strip
    end
    abort("Pillow mismatch across modes:\n#{outputs.join("\n")}") unless outputs.uniq.size == 1
    puts "downstream_pillow: ok=true modes=sys,1t,auto cases=#{outputs.first.split('|').size}"
  end

  def verify_poppler_modes
    pdf_gen = File.join(WORK, 'gen_pdf.py')
    pdf_path = File.join(WORK, 'sample.pdf')
    File.write(pdf_gen, PDF_GEN_PY)
    run!(['python3', pdf_gen, pdf_path])

    %w[none lzw deflate packbits].each do |comp|
      hashes = %i[sys rust_1t rust_auto].map do |mode|
        prefix = File.join(WORK, "poppler_#{comp}_#{mode}")
        run!(['pdftoppm', '-tiff', '-tiffcompression', comp, '-r', '72', pdf_path, prefix],
             env: env_for(mode))
        pages = Dir.glob("#{prefix}-*.tif")
        abort("Poppler produced wrong page count for #{comp}: #{pages.size}") unless pages.size == 2

        h_out, = run!(['python3', '-c',
                       'import hashlib,sys; from PIL import Image; ' \
                       'print(" ".join(hashlib.sha256(Image.open(p).tobytes()).hexdigest()[:12] for p in sys.argv[1:]))',
                       *pages], env: { 'LD_PRELOAD' => '' })
        h_out.strip
      end
      abort("Poppler pixel mismatch for #{comp}: #{hashes.inspect}") unless hashes.uniq.size == 1
    end
    puts 'downstream_poppler: ok=true compressions=none,lzw,deflate,packbits pages=2 modes=sys,1t,auto'
  end

  def verify_magick_modes
    cases = [
      ['None', []],
      ['LZW', []],
      ['Zip', []],
      ['WebP', %w[-depth 8]],
      ['Group4', %w[-monochrome]],
      ['LZW_tiled', %w[-compress LZW -define tiff:tile-geometry=64x64]]
    ]
    cases.each do |comp, extra|
      tifs = []
      hashes = %i[sys rust_1t rust_auto].map do |mode|
        tif = File.join(WORK, "magick_#{comp}_#{mode}.tif")
        png = File.join(WORK, "magick_#{comp}_#{mode}.png")
        comp_args = comp == 'LZW_tiled' ? extra : [*extra, '-compress', comp]
        run!(['magick', '-size', '256x192', 'gradient:navy-gold', *comp_args, tif], env: env_for(mode))
        run!(['magick', tif, png], env: env_for(mode))
        id_out, = run!(['magick', 'identify', '-format', '%w %h %z %#', tif], env: env_for(mode))
        parts = id_out.strip.split
        abort("ImageMagick bad identify #{id_out}") unless parts[0] == '256' && parts[1] == '192'

        tifs << tif
        parts.last
      end
      if comp == 'WebP'
        abort("ImageMagick WebP 1t vs auto mismatch: #{hashes.inspect}") unless hashes[1] == hashes[2]

        _out, err, _st = Open3.capture3('magick', 'compare', '-metric', 'RMSE', tifs[0], tifs[1], 'null:')
        norm = err[/\(([^)]+)\)/, 1].to_f
        abort("ImageMagick WebP RMSE too high: #{err}") unless norm.positive? && norm < 0.02
      else
        abort("ImageMagick hash mismatch for #{comp}: #{hashes.inspect}") unless hashes.uniq.size == 1
      end
    end
    puts 'downstream_imagemagick: ok=true codecs=None,LZW,Zip,WebP,Group4,LZW_tiled modes=sys,1t,auto'
  end

  def verify_gdal_qt_gs_auto
    %w[1 auto].each do |tmode|
      env = { 'LIBTIFF_RS_THREADS' => tmode }
      out, = run!(['ruby', File.join(ROOT, 'compat/r6c_ecosystem_verify.rb')], env: env, chdir: ROOT)
      abort("r6c failed in thread mode #{tmode}:\n#{out}") unless out.include?('magick_r_WebP: ok=true')
      gs_out, = run!(['ruby', File.join(ROOT, 'compat/r6d_compat_verify.rb')], env: env, chdir: ROOT)
      abort("r6d failed in thread mode #{tmode}:\n#{gs_out}") unless gs_out.include?('ALL R6D EXTENDED COMPATIBILITY CHECKS PASSED')
    end
    puts 'downstream_gdal_geotiff_qt_gs_r6c_r6d: ok=true modes=1,auto'
  end

  def execute
    FileUtils.rm_rf(WORK)
    FileUtils.mkdir_p(WORK)
    run!(['ruby', File.join(ROOT, 'tools/package.rb'), '--skip-build', '--prefix', STAGE], chdir: ROOT)
    verify_upstream_tools_modes
    verify_pillow_modes
    verify_poppler_modes
    verify_magick_modes
    verify_gdal_qt_gs_auto
    puts 'R10_DOWNSTREAM_VERIFY_OK'
  end
end

R10DownstreamVerify.execute
