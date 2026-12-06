#!/usr/bin/env ruby
# frozen_string_literal: true

# compat/r3_pillow_and_perf.rb -- Milestone R3 (RQ4): Pillow read parity + performance.
#
# Workload 1 -- Pillow read parity suite: every .tif/.tiff under
# upstream/libtiff/test/images and upstream/image-tiff/tests/images (sorted,
# recursive) is decoded twice through an inline Python3/PIL probe: once against
# the system libtiff.so.6 and once with LD_PRELOAD=/tmp/sariel/libtiff/libtiff.so.6.
# Compared per image: open success, im.mode, im.size, getattr(im, "n_frames", 1),
# len(im.tag_v2), and the exact MD5 of im.tobytes() for every frame. When both
# sides decode OK but the bytes differ, max_abs_diff across the raw bytes is
# computed.
#
# Workload 2 -- Performance & memory benchmark (RQ4): four large 2048x2048
# RGB uint8 TIFFs (uncompressed, LZW, Deflate, JPEG-tiled 256x256) are generated
# with Pillow into /tmp/sariel/libtiff/r3_perf/. Each file is timed under both
# libraries with (a) an in-process Pillow load (median of 5 iterations) and
# (b) c_bench, a small C program (-O2 -ltiff) that opens the file 5 times and
# reads every tile/strip via TIFFReadEncodedStrip/TIFFReadEncodedTile plus
# TIFFReadRGBAImageOriented(..., ORIENTATION_TOPLEFT, 0). Max RSS KB comes from
# /usr/bin/time -v when available (a GNU time extracted into the perf dir is the
# fallback); c_bench self-reports getrusage ru_maxrss as a last resort.
#
# Outputs: compat/r3_pillow_perf_summary.json and compat/r3_pillow_perf_report.md.
# All scratch files live under /tmp/sariel/libtiff/r3_perf/.

require 'digest'
require 'fileutils'
require 'json'
require 'open3'
require 'time'

# Builds the R3 parity + benchmark document and writes JSON/Markdown reports.
module R3PillowPerf
  ROOT = File.expand_path('..', __dir__)
  PERF_DIR = '/tmp/sariel/libtiff/r3_perf'
  PRELOAD_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
  C_BENCH_BIN = File.join(PERF_DIR, 'c_bench')
  SUMMARY_JSON = File.join(ROOT, 'compat/r3_pillow_perf_summary.json')
  REPORT_MD = File.join(ROOT, 'compat/r3_pillow_perf_report.md')

  IMAGE_DIRS = [
    File.join(ROOT, 'upstream/libtiff/test/images'),
    File.join(ROOT, 'upstream/image-tiff/tests/images')
  ].freeze

  ITERATIONS = 5
  BENCH_DIM = 2048
  BENCH_FILES = %w[bench_none.tif bench_lzw.tif bench_deflate.tif bench_jpeg_tiled.tif].freeze
  VARIANTS = { 'system' => nil, 'preload' => PRELOAD_LIB }.freeze
  DECODE_FIELDS = %w[mode size n_frames tag_count].freeze
  PARITY_STATUSES = %w[identical metadata_mismatch pixel_mismatch
                       behavior_mismatch both_failed].freeze

  PROBE_PY = <<~PY
    import hashlib, json, sys
    from PIL import Image

    path, dump_dir = sys.argv[1], sys.argv[2]
    res = {"path": path, "opened": False, "mode": None, "size": None,
           "n_frames": None, "tag_count": None, "frames": [], "error": None}
    try:
        with Image.open(path) as im:
            res["opened"] = True
            res["mode"] = im.mode
            res["size"] = list(im.size)
            res["n_frames"] = int(getattr(im, "n_frames", 1))
            try:
                res["tag_count"] = len(im.tag_v2)
            except Exception:
                res["tag_count"] = None
            for i in range(max(res["n_frames"], 1)):
                im.seek(i)
                raw = im.tobytes()
                with open(f"{dump_dir}/frame_{i}.bin", "wb") as fh:
                    fh.write(raw)
                res["frames"].append({"index": i, "md5": hashlib.md5(raw).hexdigest(),
                                      "bytes": len(raw)})
    except Exception as exc:
        res["error"] = f"{type(exc).__name__}: {exc}"
    print(json.dumps(res))
  PY

  TIMING_PY = <<~PY
    import json, statistics, sys, time
    from PIL import Image

    path = sys.argv[1]
    iters = int(sys.argv[2])
    times_ms = []
    for _ in range(iters):
        start = time.perf_counter()
        im = Image.open(path)
        im.load()
        im.close()
        times_ms.append((time.perf_counter() - start) * 1000.0)
    print(json.dumps({"median_ms": statistics.median(times_ms),
                      "times_ms": [round(t, 3) for t in times_ms]}))
  PY

  GEN_PY = <<~PY
    import os, sys
    from PIL import Image

    outdir, dim = sys.argv[1], int(sys.argv[2])
    try:
        import numpy as np
        rng = np.random.default_rng(20261206)
        data = rng.integers(0, 256, (dim, dim, 3), dtype=np.uint8)
    except ImportError:
        data = os.urandom(dim * dim * 3)
    im = Image.frombuffer("RGB", (dim, dim), data)
    variants = [
        ("bench_none.tif", {}),
        ("bench_lzw.tif", {"compression": "tiff_lzw"}),
        ("bench_deflate.tif", {"compression": "deflate"}),
        ("bench_jpeg_tiled.tif", {"compression": "tiff_jpeg", "tile": (256, 256)}),
    ]
    for name, kwargs in variants:
        path = os.path.join(outdir, name)
        im.save(path, format="TIFF", **kwargs)
        print(name, os.path.getsize(path))
  PY

  C_BENCH_SRC = <<~'C'
    /* c_bench: R3 benchmark -- open a TIFF N times; each iteration reads every
     * strip/tile via TIFFReadEncodedStrip/TIFFReadEncodedTile and the full
     * RGBA raster via TIFFReadRGBAImageOriented(ORIENTATION_TOPLEFT, 0).
     * Prints per-iteration wall ms plus final peak RSS (getrusage ru_maxrss).
     */
    #include <stdio.h>
    #include <stdlib.h>
    #include <time.h>
    #include <sys/resource.h>
    #include <tiffio.h>

    static double now_ms(void)
    {
        struct timespec ts;
        clock_gettime(CLOCK_MONOTONIC, &ts);
        return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1000000.0;
    }

    int main(int argc, char **argv)
    {
        if (argc < 2) {
            fprintf(stderr, "usage: %s <file.tif> [iterations]\n", argv[0]);
            return 2;
        }
        const char *path = argv[1];
        int iters = (argc > 2) ? atoi(argv[2]) : 5;

        for (int i = 0; i < iters; i++) {
            double t0 = now_ms();
            TIFF *tif = TIFFOpen(path, "r");
            if (tif == NULL) {
                fprintf(stderr, "FAIL: TIFFOpen(%s)\n", path);
                return 1;
            }
            uint32_t width = 0, height = 0;
            (void)TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &width);
            (void)TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &height);

            if (TIFFIsTiled(tif)) {
                uint32_t ntiles = TIFFNumberOfTiles(tif);
                tmsize_t tsize = TIFFTileSize(tif);
                unsigned char *buf = (unsigned char *)_TIFFmalloc(tsize);
                for (uint32_t t = 0; t < ntiles; t++)
                    (void)TIFFReadEncodedTile(tif, t, buf, tsize);
                _TIFFfree(buf);
            } else {
                uint32_t nstrips = TIFFNumberOfStrips(tif);
                tmsize_t tsize = TIFFStripSize(tif);
                unsigned char *buf = (unsigned char *)_TIFFmalloc(tsize);
                for (uint32_t s = 0; s < nstrips; s++)
                    (void)TIFFReadEncodedStrip(tif, s, buf, tsize);
                _TIFFfree(buf);
            }

            uint32_t *raster =
                (uint32_t *)_TIFFmalloc((tmsize_t)width * (tmsize_t)height * sizeof(uint32_t));
            int ok = TIFFReadRGBAImageOriented(tif, width, height, raster,
                                               ORIENTATION_TOPLEFT, 0);
            _TIFFfree(raster);
            TIFFClose(tif);
            if (!ok) {
                fprintf(stderr, "FAIL: TIFFReadRGBAImageOriented(%s)\n", path);
                return 1;
            }
            printf("ms=%.3f\n", now_ms() - t0);
        }

        struct rusage ru;
        getrusage(RUSAGE_SELF, &ru);
        printf("rss_kb=%ld\n", (long)ru.ru_maxrss);
        return 0;
    }
  C

  class << self
    def main
      return print_help if ARGV.include?('-h') || ARGV.include?('--help')

      run_all
    end

    def print_help
      puts 'Usage: compat/r3_pillow_and_perf.rb [--help]'
      puts 'Runs the R3 Pillow parity suite + benchmark; writes compat/r3_pillow_perf_summary.json'
      puts 'and compat/r3_pillow_perf_report.md. Scratch files: /tmp/sariel/libtiff/r3_perf/.'
    end

    def run_all
      prepare_workspace
      verify_environment
      parity = run_parity_suite
      bench = run_benchmark
      document = build_document(parity, bench)
      write_outputs(document)
      print_summary(document)
    end

    def prepare_workspace
      FileUtils.mkdir_p(PERF_DIR)
      FileUtils.rm_rf(Dir.glob(File.join(PERF_DIR, 'dump_*')))
      FileUtils.rm_f(BENCH_FILES.map { |name| File.join(PERF_DIR, name) })
    end

    def verify_environment
      raise "missing prebuilt library: #{PRELOAD_LIB}" unless File.exist?(PRELOAD_LIB)

      missing = %w[python3 gcc].reject { |tool| which?(tool) }
      raise "missing required tools: #{missing.join(', ')}" unless missing.empty?
    end

    def which?(tool)
      _out, _err, status = Open3.capture3('which', tool)
      status.success?
    end

    def collect_images
      IMAGE_DIRS.flat_map do |dir|
        Dir.glob(File.join(dir, '**', '*.{tif,tiff}')).select { |path| File.file?(path) }
      end.sort
    end

    def relative_path(path)
      path.delete_prefix("#{ROOT}/")
    end

    def run_parity_suite
      images = collect_images
      total = images.size
      results = images.each_with_index.map do |path, index|
        puts format('Parity [%<i>3d/%<n>3d] %<p>s', i: index + 1, n: total, p: relative_path(path))
        probe_pair(path)
      end
      { 'total' => total, 'counts' => parity_counts(results), 'images' => results }
    end

    def parity_counts(results)
      PARITY_STATUSES.to_h do |status|
        [status, results.count { |result| result['status'] == status }]
      end
    end

    def probe_pair(path)
      sys_dir = File.join(PERF_DIR, 'dump_sys')
      pre_dir = File.join(PERF_DIR, 'dump_pre')
      prepare_dumps(sys_dir, pre_dir)
      system_result = run_probe(path, sys_dir, nil)
      preload_result = run_probe(path, pre_dir, PRELOAD_LIB)
      comparison = compare_probes(system_result, preload_result, sys_dir, pre_dir)
      FileUtils.rm_rf([sys_dir, pre_dir])
      { 'path' => relative_path(path), 'system' => system_result,
        'preload' => preload_result }.merge(comparison)
    end

    def prepare_dumps(sys_dir, pre_dir)
      FileUtils.rm_rf([sys_dir, pre_dir])
      FileUtils.mkdir_p([sys_dir, pre_dir])
    end

    def run_probe(path, dump_dir, preload)
      out, err, status = Open3.capture3(probe_env(preload), 'python3', '-c', PROBE_PY, path, dump_dir)
      raise "probe failed for #{path}: #{err.strip}" unless status.success?

      result = JSON.parse(out)
      result['stderr'] = err.strip[0, 240] unless err.strip.empty?
      result
    end

    def probe_env(preload)
      preload ? { 'LD_PRELOAD' => preload } : {}
    end

    def compare_probes(system_result, preload_result, sys_dir, pre_dir)
      if system_result['opened'] != preload_result['opened']
        return { 'status' => 'behavior_mismatch',
                 'details' => { 'system_opened' => system_result['opened'],
                                'preload_opened' => preload_result['opened'],
                                'system_error' => system_result['error'],
                                'preload_error' => preload_result['error'] } }
      end
      return both_failed(system_result, preload_result) unless system_result['opened']

      fields = decoded_fields_diff(system_result, preload_result)
      return { 'status' => 'metadata_mismatch', 'details' => { 'fields' => fields } } unless fields.empty?

      pixel_comparison(system_result, preload_result, sys_dir, pre_dir)
    end

    def both_failed(system_result, preload_result)
      { 'status' => 'both_failed',
        'details' => { 'system_error' => system_result['error'],
                       'preload_error' => preload_result['error'] } }
    end

    def decoded_fields_diff(system_result, preload_result)
      DECODE_FIELDS.filter_map do |field|
        next if system_result[field] == preload_result[field]

        "#{field}: system=#{system_result[field].inspect} preload=#{preload_result[field].inspect}"
      end
    end

    def pixel_comparison(system_result, preload_result, sys_dir, pre_dir)
      frames_equal = system_result['frames'] == preload_result['frames']
      errors_equal = system_result['error'] == preload_result['error']
      return { 'status' => 'identical', 'details' => {} } if frames_equal && errors_equal

      index = first_diff_index(system_result['frames'], preload_result['frames'])
      details = { 'frame_index' => index }
      details['max_abs_diff'] = frame_max_diff(sys_dir, pre_dir, index) if index
      details['system_error'] = system_result['error'] if system_result['error']
      details['preload_error'] = preload_result['error'] if preload_result['error']
      { 'status' => 'pixel_mismatch', 'details' => details }
    end

    def first_diff_index(system_frames, preload_frames)
      common = [system_frames.length, preload_frames.length].min
      (0...common).find { |i| system_frames[i] != preload_frames[i] } || common
    end

    def frame_max_diff(sys_dir, pre_dir, index)
      system_path = File.join(sys_dir, "frame_#{index}.bin")
      preload_path = File.join(pre_dir, "frame_#{index}.bin")
      return nil unless File.exist?(system_path) && File.exist?(preload_path)

      max_abs_diff_bytes(File.binread(system_path), File.binread(preload_path))
    end

    def max_abs_diff_bytes(system_bytes, preload_bytes)
      limit = [system_bytes.bytesize, preload_bytes.bytesize].min
      max = 0
      limit.times do |i|
        delta = (system_bytes.getbyte(i) - preload_bytes.getbyte(i)).abs
        max = delta if delta > max
      end
      max
    end

    def clip(text, limit = 220)
      text.to_s[0, limit]
    end

    def run_benchmark
      puts 'Generating 2048x2048 benchmark TIFFs...'
      generate_bench_images
      puts 'Compiling c_bench...'
      compile_c_bench
      BENCH_FILES.map { |name| bench_file(File.join(PERF_DIR, name)) }
    end

    def generate_bench_images
      _out, err, status = Open3.capture3('python3', '-c', GEN_PY, PERF_DIR, BENCH_DIM.to_s)
      raise "bench image generation failed: #{err.strip}" unless status.success?

      missing = BENCH_FILES.reject { |name| File.exist?(File.join(PERF_DIR, name)) }
      raise "missing generated bench images: #{missing.join(', ')}" unless missing.empty?
    end

    def compile_c_bench
      source = File.join(PERF_DIR, 'c_bench.c')
      File.write(source, C_BENCH_SRC)
      _out, err, status = Open3.capture3('gcc', '-O2', '-o', C_BENCH_BIN, source,
                                         "-I#{File.join(ROOT, 'include')}", '-ltiff')
      raise "c_bench compile failed: #{err.strip}" unless status.success?
    end

    def bench_file(path)
      puts "  Benchmarking #{File.basename(path)}..."
      { 'file' => File.basename(path),
        'pillow' => variant_results { |preload| pillow_bench(path, preload) },
        'c_bench' => variant_results { |preload| c_bench_run(path, preload) } }
    end

    def variant_results
      VARIANTS.to_h { |label, preload| [label, yield(preload)] }
    end

    def pillow_bench(path, preload)
      out, err, status = Open3.capture3(probe_env(preload), 'python3', '-c', TIMING_PY, path,
                                        ITERATIONS.to_s)
      raise "pillow bench failed for #{path}: #{err.strip}" unless status.success?

      JSON.parse(out)
    end

    def c_bench_run(path, preload)
      env = probe_env(preload)
      return timed_c_bench(env, path) if time_binary

      plain_c_bench(env, path)
    end

    def timed_c_bench(env, path)
      out, err, status = Open3.capture3(env, time_binary, '-v', C_BENCH_BIN, path)
      raise "c_bench failed for #{path}: #{err.strip}" unless status.success?

      times = parse_c_bench_times(out)
      { 'median_ms' => median(times), 'times_ms' => times,
        'max_rss_kb' => parse_time_v_rss(err), 'rss_source' => time_binary }
    end

    def plain_c_bench(env, path)
      out, err, status = Open3.capture3(env, C_BENCH_BIN, path)
      raise "c_bench failed for #{path}: #{err.strip}" unless status.success?

      times = parse_c_bench_times(out)
      { 'median_ms' => median(times), 'times_ms' => times,
        'max_rss_kb' => parse_internal_rss(out), 'rss_source' => 'getrusage' }
    end

    def time_binary
      return @time_binary if defined?(@time_binary)

      @time_binary = resolve_time_binary
    end

    def resolve_time_binary
      candidates = ['/usr/bin/time', File.join(PERF_DIR, 'time')]
      found = candidates.find { |candidate| File.executable?(candidate) }
      return found if found

      extract_time_binary
    end

    def extract_time_binary
      deb = Dir.glob(File.join(PERF_DIR, 'time_*.deb')).first
      return nil unless deb && which?('dpkg-deb')

      target = File.join(PERF_DIR, 'timepkg')
      _out, _err, status = Open3.capture3('dpkg-deb', '-x', deb, target)
      return nil unless status.success? && File.exist?(File.join(target, 'usr/bin/time'))

      extracted = File.join(target, 'usr/bin/time')
      FileUtils.cp(extracted, File.join(PERF_DIR, 'time'))
      FileUtils.chmod(0o755, File.join(PERF_DIR, 'time'))
      File.join(PERF_DIR, 'time')
    end

    def parse_c_bench_times(output)
      output.scan(/ms=([\d.]+)/).flatten.map(&:to_f)
    end

    def parse_time_v_rss(stderr_text)
      stderr_text[/Maximum resident set size \(kbytes\): (\d+)/, 1]&.to_i
    end

    def parse_internal_rss(stdout_text)
      stdout_text[/rss_kb=(\d+)/, 1]&.to_i
    end

    def median(values)
      return nil if values.empty?

      sorted = values.sort
      middle = sorted.length / 2
      return sorted[middle] if sorted.length.odd?

      (sorted[middle - 1] + sorted[middle]) / 2.0
    end

    def build_document(parity, bench)
      { 'generated_at' => Time.now.utc.iso8601, 'environment' => environment_info,
        'parity' => parity,
        'benchmark' => { 'iterations' => ITERATIONS, 'dimension' => BENCH_DIM, 'files' => bench } }
    end

    def environment_info
      { 'python' => capture('python3', '--version'),
        'pillow' => capture('python3', '-c', 'import PIL; print(PIL.__version__)'),
        'system_libtiff' => system_libtiff_path,
        'preload_lib' => PRELOAD_LIB,
        'preload_sha256' => Digest::SHA256.file(PRELOAD_LIB).hexdigest,
        'time_binary' => time_binary,
        'c_bench_flags' => "gcc -O2 -I#{File.join(ROOT, 'include')} -ltiff" }
    end

    def system_libtiff_path
      return nil unless which?('ldconfig')

      line = capture('ldconfig', '-p').lines.find { |entry| entry.include?('libtiff.so.6') }
      return nil unless line

      match = line.match(%r{=>\s*(\S+)\s*$})
      match ? match[1] : nil
    end

    def capture(*command)
      out, _err, status = Open3.capture3(*command)
      raise "command failed: #{command.join(' ')}" unless status.success?

      out.strip
    end

    def write_outputs(document)
      FileUtils.mkdir_p(File.dirname(SUMMARY_JSON))
      File.write(SUMMARY_JSON, "#{JSON.pretty_generate(document)}\n")
      File.write(REPORT_MD, render_report(document))
    end

    def render_report(document)
      sections = [report_header(document), report_parity(document['parity']),
                  report_benchmark(document['benchmark']), report_notes]
      "#{sections.map(&:chomp).join("\n\n")}\n"
    end

    def report_header(document)
      env = document['environment']
      bench = document['benchmark']
      <<~MD
        # R3 Pillow Read Parity & Performance Report

        Generated: #{document['generated_at']} (Ruby #{RUBY_VERSION})

        ## Environment

        - Python: #{env['python']}, Pillow #{env['pillow']}
        - System libtiff: #{env['system_libtiff'] || 'default linker resolution'}
        - Preloaded libtiff: `#{env['preload_lib']}` (sha256 #{env['preload_sha256'][0, 16]}...)
        - Max RSS source: `#{env['time_binary'] || 'c_bench getrusage fallback'}`
        - Benchmark files: #{bench['dimension']}x#{bench['dimension']} RGB uint8, #{bench['files'].size} variants
        - c_bench: #{bench['iterations']} iterations per file, `#{env['c_bench_flags']}`
      MD
    end

    def report_parity(parity)
      lines = ['## Pillow Read Parity Suite', '', "Images compared: #{parity['total']}", '',
               '| status | count |', '| --- | --- |']
      parity['counts'].each { |status, count| lines << "| #{status} | #{count} |" }
      lines << ''
      lines << parity_mismatch_table(parity['images'])
      lines.join("\n")
    end

    def parity_mismatch_table(images)
      interesting = images.reject { |image| image['status'] == 'identical' }
      return '_Every image decoded byte-identically under both libraries._' if interesting.empty?

      lines = ['| image | status | details |', '| --- | --- | --- |']
      interesting.each do |image|
        detail = JSON.generate(image['details']).sub(ROOT, '.')
        lines << "| #{image['path']} | #{image['status']} | #{clip(detail, 200)} |"
      end
      lines.join("\n")
    end

    def report_benchmark(bench)
      lines = ['## Performance & Memory Benchmark (RQ4)', '',
               "Median of #{bench['iterations']} iterations per cell; #{bench['dimension']}x#{bench['dimension']} RGB uint8 TIFFs.",
               '',
               '| file | Pillow sys ms | Pillow pre ms | c_bench sys ms | c_bench pre ms | RSS sys KB | RSS pre KB |',
               '| --- | --- | --- | --- | --- | --- | --- |']
      bench['files'].each { |entry| lines << bench_row(entry) }
      lines.join("\n")
    end

    def bench_row(entry)
      pillow = entry['pillow']
      cbench = entry['c_bench']
      cells = [entry['file'], fmt(pillow['system']['median_ms']), fmt(pillow['preload']['median_ms']),
               fmt(cbench['system']['median_ms']), fmt(cbench['preload']['median_ms']),
               cbench['system']['max_rss_kb'], cbench['preload']['max_rss_kb']]
      "| #{cells.join(' | ')} |"
    end

    def fmt(value)
      value ? format('%.2f', value) : 'n/a'
    end

    def report_notes
      <<~MD
        ## Notes

        - Parity probe fields: open success, `im.mode`, `im.size`, `getattr(im, "n_frames", 1)`,
          `len(im.tag_v2)`, per-frame MD5 of `im.tobytes()`; `max_abs_diff` is computed across raw
          bytes when both sides decode OK but the bytes differ.
        - `both_failed` with `UnidentifiedImageError` means Pillow cannot identify the format at
          all (e.g. 32/64-bit float TIFFs); identical behaviour on both libraries.
        - c_bench per iteration: TIFFOpen, read every strip via TIFFReadEncodedStrip or every tile
          via TIFFReadEncodedTile, then TIFFReadRGBAImageOriented(ORIENTATION_TOPLEFT, stop=0).
        - Pillow timings are in-process (Image.open + load); c_bench reopens the file each iteration.
      MD
    end

    def print_summary(document)
      puts "Wrote #{SUMMARY_JSON}"
      puts "Wrote #{REPORT_MD}"
      puts parity_counts_line(document['parity'])
      puts ''
      puts bench_header_line
      document['benchmark']['files'].each { |entry| puts bench_line(entry) }
    end

    def parity_counts_line(parity)
      counts = parity['counts'].map { |status, count| "#{status}=#{count}" }.join(' ')
      "Parity: #{parity['total']} images -- #{counts}"
    end

    def bench_header_line
      %w[file pillow_sys pillow_pre c_sys_ms c_pre_ms rss_sys_kb rss_pre_kb]
        .map { |column| column.ljust(22) }.join
    end

    def bench_line(entry)
      pillow = entry['pillow']
      cbench = entry['c_bench']
      values = [entry['file'], fmt(pillow['system']['median_ms']), fmt(pillow['preload']['median_ms']),
                fmt(cbench['system']['median_ms']), fmt(cbench['preload']['median_ms']),
                cbench['system']['max_rss_kb'], cbench['preload']['max_rss_kb']]
      values.map { |value| value.to_s.ljust(22) }.join
    end
  end
end

R3PillowPerf.main if __FILE__ == $PROGRAM_NAME
