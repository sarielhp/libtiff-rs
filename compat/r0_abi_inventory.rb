#!/usr/bin/env ruby
# frozen_string_literal: true

# compat/r0_abi_inventory.rb -- Milestone R0 ABI inventory for libtiff.
#
# Extracts exported defined symbols (with version nodes) from the system
# libtiff.so.6 via readelf, cross-checks them against the upstream version
# script libtiff.map, extracts TIFF*/_TIFF* undefined imports from installed
# consumers via nm, assigns every export to a tier, and writes
# compat/r0_abi_inventory.json.
#
# Tier definitions (see compat/r0_gap_analysis.md for discussion):
#   tier1_core_read       open/close/client/options, directory read/nav,
#                         TIFFGetField*, geometry/sizes, read functions.
#   tier2_compat_extended field/tag introspection and extension, codec
#                         queries, TIFFPrintDirectory, colour conversion.
#   tier3_hooks_infra     error/warning handlers, all _TIFF* hooks/utilities,
#                         handle accessors (FileName, Fileno, Clientdata,
#                         Get*Proc, GetVersion, mode/client-info, Is* state).
#   tier4_write_deferred  TIFFSetField/VSetField, TIFFWrite*, TIFFFlush*,
#                         directory creation/rewrite/checkpoint/unlink and
#                         other write-side setup.
#   tier5_other           everything else (Swab*, BitRevTable/ReverseBits,
#                         RegisterCODEC/UnRegisterCODEC, rare utilities).

require 'fileutils'
require 'json'
require 'open3'

# Builds the R0 ABI inventory document and writes it as JSON.
module R0AbiInventory
  ROOT = File.expand_path('..', __dir__)
  LIBTIFF_PATH = '/usr/lib/x86_64-linux-gnu/libtiff.so.6'
  MAP_PATH = File.join(ROOT, 'upstream/libtiff/libtiff/libtiff.map')
  OUTPUT_PATH = File.join(ROOT, 'compat/r0_abi_inventory.json')

  CONSUMERS = {
    'pillow' => '/usr/lib/python3/dist-packages/PIL/_imaging.cpython-314-x86_64-linux-gnu.so',
    'imagemagick' => '/usr/lib/x86_64-linux-gnu/ImageMagick-7.1.2/modules-Q16/coders/tiff.so',
    'gdal' => '/usr/lib/x86_64-linux-gnu/libgdal.so.39',
    'poppler' => '/usr/lib/x86_64-linux-gnu/libpoppler.so.162',
    'libgeotiff' => '/usr/lib/x86_64-linux-gnu/libgeotiff.so.5',
    'qtiff' => '/usr/lib/x86_64-linux-gnu/qt6/plugins/imageformats/libqtiff.so'
  }.freeze

  TIER_ORDER = %w[tier1_core_read tier2_compat_extended tier3_hooks_infra
                  tier4_write_deferred tier5_other].freeze

  TIER1 = %w[
    TIFFCheckTile TIFFCleanup TIFFClientOpen TIFFClientOpenExt TIFFClose
    TIFFComputeStrip TIFFComputeTile TIFFCurrentDirectory TIFFCurrentDirOffset
    TIFFCurrentRow TIFFCurrentStrip TIFFCurrentTile TIFFFdOpen TIFFFdOpenExt
    TIFFDefaultStripSize TIFFDefaultTileSize TIFFFreeDirectory TIFFGetField
    TIFFGetFieldDefaulted TIFFGetStrileByteCount TIFFGetStrileByteCountWithErr
    TIFFGetStrileOffset TIFFGetStrileOffsetWithErr TIFFIsTiled TIFFLastDirectory
    TIFFNumberOfDirectories TIFFNumberOfStrips TIFFNumberOfTiles TIFFOpen
    TIFFOpenExt TIFFOpenOptionsAlloc TIFFOpenOptionsFree
    TIFFOpenOptionsSetErrorHandlerExtR TIFFOpenOptionsSetMaxCumulatedMemAlloc
    TIFFOpenOptionsSetMaxSingleMemAlloc TIFFOpenOptionsSetWarnAboutUnknownTags
    TIFFOpenOptionsSetWarningHandlerExtR TIFFRasterScanlineSize
    TIFFRasterScanlineSize64 TIFFRawStripSize TIFFRawStripSize64
    TIFFReadBufferSetup TIFFReadCustomDirectory TIFFReadDirectory
    TIFFReadEncodedStrip TIFFReadEncodedTile TIFFReadEXIFDirectory
    TIFFReadFromUserBuffer TIFFReadGPSDirectory TIFFReadRawStrip
    TIFFReadRawTile TIFFReadRGBAImage TIFFReadRGBAImageOriented
    TIFFReadRGBAStrip TIFFReadRGBAStripExt TIFFReadRGBATile TIFFReadRGBATileExt
    TIFFReadScanline TIFFReadTile TIFFRGBAImageBegin TIFFRGBAImageEnd
    TIFFRGBAImageGet TIFFRGBAImageOK TIFFScanlineSize TIFFScanlineSize64
    TIFFSetDirectory TIFFSetSubDirectory TIFFStripSize TIFFStripSize64
    TIFFTileRowSize TIFFTileRowSize64 TIFFTileSize TIFFTileSize64
    TIFFVGetField TIFFVGetFieldDefaulted TIFFVStripSize TIFFVStripSize64
    TIFFVTileSize TIFFVTileSize64
  ].freeze

  TIER2 = %w[
    TIFFAccessTagMethods TIFFCIELabToRGBInit TIFFCIELabToXYZ TIFFDataWidth
    TIFFFieldDataType TIFFFieldIsAnonymous TIFFFieldName TIFFFieldPassCount
    TIFFFieldReadCount TIFFFieldSetGetCountSize TIFFFieldSetGetSize TIFFFieldTag
    TIFFFieldWithName TIFFFieldWithTag TIFFFieldWriteCount TIFFFindCODEC
    TIFFFindField TIFFGetConfiguredCODECs TIFFGetMaxCompressionRatio
    TIFFGetTagListCount TIFFGetTagListEntry TIFFIsCODECConfigured
    TIFFMergeFieldInfo TIFFPrintDirectory TIFFSetTagExtender TIFFXYZToRGB
    TIFFYCbCrToRGBInit TIFFYCbCrtoRGB
  ].freeze

  TIER3 = %w[
    TIFFClientdata TIFFError TIFFErrorExt TIFFErrorExtR TIFFFileName TIFFFileno
    TIFFGetClientInfo TIFFGetCloseProc TIFFGetMapFileProc TIFFGetMode
    TIFFGetReadProc TIFFGetSeekProc TIFFGetSizeProc TIFFGetUnmapFileProc
    TIFFGetVersion TIFFGetWriteProc TIFFIsBigEndian TIFFIsBigTIFF
    TIFFIsByteSwapped TIFFIsMSB2LSB TIFFIsUpSampled TIFFSetClientdata
    TIFFSetClientInfo TIFFSetErrorHandler TIFFSetErrorHandlerExt TIFFSetFileName
    TIFFSetFileno TIFFSetMode TIFFSetWarningHandler TIFFSetWarningHandlerExt
    TIFFWarning TIFFWarningExt TIFFWarningExtR
  ].freeze

  TIER4 = %w[
    TIFFCheckpointDirectory TIFFCreateCustomDirectory TIFFCreateDirectory
    TIFFCreateEXIFDirectory TIFFCreateGPSDirectory TIFFDeferStrileArrayWriting
    TIFFFlush TIFFFlushData TIFFForceStrileArrayWriting TIFFRewriteDirectory
    TIFFSetCompressionScheme TIFFSetField TIFFSetupStrips TIFFSetWriteOffset
    TIFFUnlinkDirectory TIFFUnsetField TIFFVSetField TIFFWriteBufferSetup
    TIFFWriteCheck TIFFWriteCustomDirectory TIFFWriteDirectory
    TIFFWriteEncodedStrip TIFFWriteEncodedTile TIFFWriteRawStrip
    TIFFWriteRawTile TIFFWriteScanline TIFFWriteTile
  ].freeze

  class << self
    def main
      if help_arg?
        puts 'Usage: compat/r0_abi_inventory.rb'
        puts 'Generates compat/r0_abi_inventory.json from system libtiff and consumers.'
        return nil
      end
      data = build_data
      write_output(data)
      print_summary(data['summary'], data['cross_check'])
      nil
    end

    def help_arg?
      %w[-h --help].include?(ARGV.first.to_s)
    end

    def build_data
      exports, binary_versions = readelf_exports
      by_name = index_exports(exports)
      map_by_name, map_versions = parse_map(MAP_PATH)
      imports = consumer_imports(by_name)
      symbols = build_symbols(exports, imports)
      cross = cross_check(by_name, map_by_name, binary_versions, map_versions)
      build_document(symbols, imports, cross, binary_versions, map_versions)
    end

    def run_cmd(*args)
      out, err, status = Open3.capture3(*args)
      raise "command failed: #{args.join(' ')}: #{err.strip}" unless status.success?

      out
    end

    def split_symbol_version(field)
      base, sep, ver = field.partition('@@')
      return [base, ver] unless sep.empty?

      base2, sep2, ver2 = base.partition('@')
      [base2, sep2.empty? ? nil : ver2]
    end

    def parse_readelf_line(line)
      fields = line.split
      return nil if fields.length < 8
      return nil unless fields[0].match?(/\A\d+:\z/)

      name, version = split_symbol_version(fields[7])
      { 'name' => name, 'version' => version, 'type' => fields[3],
        'bind' => fields[4], 'ndx' => fields[6] }
    end

    def export_record?(rec)
      rec['ndx'] != 'UND' && rec['ndx'] != 'ABS' && !rec['version'].nil?
    end

    def readelf_exports
      parsed = run_cmd('readelf', '--dyn-syms', '-W', LIBTIFF_PATH)
               .lines.filter_map { |line| parse_readelf_line(line) }
      exports = parsed.select { |rec| export_record?(rec) }
                      .map { |rec| { 'name' => rec['name'], 'version' => rec['version'] } }
      versions = parsed.select { |rec| rec['ndx'] == 'ABS' }.map { |rec| rec['name'] }
      [exports.sort_by { |entry| entry['name'] }, versions.uniq]
    end

    def map_version_node(line)
      match = line.match(/\A\s*(LIBTIFF_[0-9.]+)\s*\{/)
      match ? match[1] : nil
    end

    def map_symbol_name(line)
      trimmed = line.strip.sub(/;\z/, '')
      return nil unless trimmed.match?(/\A[A-Za-z_]\w*\z/)
      return nil if %w[global local].include?(trimmed)

      trimmed.start_with?('TIFF', '_TIFF') ? trimmed : nil
    end

    def parse_map(path)
      current = nil
      versions = []
      result = {}
      File.readlines(path).each do |line|
        node = map_version_node(line)
        if node
          current = node
          versions << node
          next
        end
        name = map_symbol_name(line)
        result[name] = current if name && current
      end
      [result, versions.uniq]
    end

    def parse_nm_line(line)
      fields = line.split
      return nil if fields.length < 2
      return nil unless fields[0] == 'U'

      fields[1].split('@').first
    end

    def nm_undefined(path)
      return [] unless File.exist?(path)

      lines = run_cmd('nm', '-D', '-u', path).lines
      lines.filter_map { |line| parse_nm_line(line) }
           .select { |name| name.start_with?('TIFF', '_TIFF') }
           .uniq.sort
    end

    def consumer_imports(export_by_name)
      CONSUMERS.transform_values do |path|
        nm_undefined(path).select { |name| export_by_name.key?(name) }
      end
    end

    def index_exports(exports)
      exports.to_h { |entry| [entry['name'], entry['version']] }
    end

    def tier_for(name)
      return 'tier4_write_deferred' if TIER4.include?(name)
      return 'tier3_hooks_infra' if name.start_with?('_TIFF') || TIER3.include?(name)
      return 'tier2_compat_extended' if TIER2.include?(name)
      return 'tier1_core_read' if TIER1.include?(name)

      'tier5_other'
    end

    def consumers_for(name, imports)
      CONSUMERS.keys.select { |consumer| imports[consumer].include?(name) }
    end

    def build_symbols(exports, imports)
      exports.map do |entry|
        { 'name' => entry['name'], 'version' => entry['version'],
          'tier' => tier_for(entry['name']),
          'imported_by' => consumers_for(entry['name'], imports) }
      end
    end

    def version_key(version)
      version.to_s.sub(/\ALIBTIFF_/, '').split('.').map(&:to_i)
    end

    def count_by_version(symbols, version_nodes)
      counts = version_nodes.to_h { |version| [version, 0] }
      symbols.each do |sym|
        counts[sym['version']] = counts.fetch(sym['version'], 0) + 1
      end
      counts.sort_by { |version, _count| version_key(version) }.to_h
    end

    def count_by_tier(symbols)
      counts = TIER_ORDER.to_h { |tier| [tier, 0] }
      symbols.each { |sym| counts[sym['tier']] += 1 }
      counts
    end

    def count_by_consumer(imports)
      CONSUMERS.keys.to_h { |consumer| [consumer, imports[consumer].size] }
    end

    def tier5_imported(symbols)
      symbols.select { |sym| sym['tier'] == 'tier5_other' && !sym['imported_by'].empty? }
             .map { |sym| sym['name'] }
    end

    def mismatch_entry(name, binary_by_name, map_by_name)
      return nil if binary_by_name[name] == map_by_name[name]

      { 'name' => name, 'binary_version' => binary_by_name[name],
        'map_version' => map_by_name[name] }
    end

    def version_mismatches(binary_by_name, map_by_name)
      common = (binary_by_name.keys & map_by_name.keys).sort
      common.filter_map { |name| mismatch_entry(name, binary_by_name, map_by_name) }
    end

    def cross_check(binary_by_name, map_by_name, binary_versions, map_versions)
      mismatches = version_mismatches(binary_by_name, map_by_name)
      { 'binary_path' => LIBTIFF_PATH, 'map_path' => MAP_PATH,
        'binary_export_count' => binary_by_name.size,
        'map_symbol_count' => map_by_name.size,
        'matched_count' => (binary_by_name.keys & map_by_name.keys).size,
        'only_in_binary' => (binary_by_name.keys - map_by_name.keys).sort,
        'only_in_map' => (map_by_name.keys - binary_by_name.keys).sort,
        'version_mismatches' => mismatches,
        'version_mismatch_count' => mismatches.size,
        'binary_version_nodes' => binary_versions,
        'map_version_nodes' => map_versions,
        'binary_version_node_count' => binary_versions.size,
        'map_version_node_count' => map_versions.size }
    end

    def consumers_map(imports)
      CONSUMERS.to_h do |name, path|
        entry = { 'path' => path, 'exists' => File.exist?(path),
                  'imported_count' => imports[name].size, 'symbols' => imports[name] }
        [name, entry]
      end
    end

    def notes
      ['libvips is not installed on this host.',
       'LIBTIFF_4.3 is a version node in libtiff.map and in the binary ' \
       '(ABS symbol) but defines no exported symbols.',
       'Consumer imports are nm -D -u TIFF* / _TIFF* undefined symbols ' \
       'intersected with the libtiff exports listed in symbols.']
    end

    def source_info
      { 'libtiff_path' => LIBTIFF_PATH,
        'libtiff_command' => "readelf --dyn-syms -W #{LIBTIFF_PATH}",
        'map_path' => MAP_PATH,
        'consumer_command' => 'nm -D -u <consumer binary>' }
    end

    def build_summary(symbols, imports, binary_versions, map_versions)
      all_versions = (map_versions + binary_versions).uniq
      { 'total_exports' => symbols.size,
        'by_version' => count_by_version(symbols, all_versions),
        'by_tier' => count_by_tier(symbols),
        'by_consumer' => count_by_consumer(imports),
        'total_consumers' => imports.size,
        'libvips_installed' => false,
        'libvips_note' => 'libvips is not installed on this host.',
        'tier5_imported_symbols' => tier5_imported(symbols) }
    end

    def alias_summary(summary)
      summary.merge('total' => summary['total_exports'],
                    'exports_by_version' => summary['by_version'],
                    'exports_by_tier' => summary['by_tier'],
                    'imports_by_consumer' => summary['by_consumer'])
    end

    def build_document(symbols, imports, cross, binary_versions, map_versions)
      summary = alias_summary(build_summary(symbols, imports, binary_versions, map_versions))
      { 'generated_from' => source_info, 'summary' => summary,
        'consumers' => consumers_map(imports), 'cross_check' => cross,
        'symbols' => symbols, 'notes' => notes }
    end

    def write_output(data)
      FileUtils.mkdir_p(File.dirname(OUTPUT_PATH))
      File.write(OUTPUT_PATH, "#{JSON.pretty_generate(data)}\n")
    end

    def print_summary(summary, cross)
      puts "Wrote #{OUTPUT_PATH}"
      puts "Total exports: #{summary['total_exports']}"
      puts "By version: #{summary['by_version'].inspect}"
      puts "By tier: #{summary['by_tier'].inspect}"
      puts "By consumer: #{summary['by_consumer'].inspect}"
      puts "libvips_installed: #{summary['libvips_installed']}"
      puts "tier5_imported_symbols: #{summary['tier5_imported_symbols'].inspect}"
      puts "Cross-check: matched=#{cross['matched_count']} " \
           "only_in_binary=#{cross['only_in_binary'].inspect} " \
           "only_in_map=#{cross['only_in_map'].inspect} " \
           "version_mismatches=#{cross['version_mismatch_count']}"
    end
  end
end

R0AbiInventory.main if __FILE__ == $PROGRAM_NAME
