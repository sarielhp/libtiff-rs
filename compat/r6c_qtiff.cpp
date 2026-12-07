#include <QBuffer>
#include <QByteArray>
#include <QGuiApplication>
#include <QImage>
#include <QImageReader>
#include <QImageWriter>
#include <cstdio>
#include <cstring>

static int check_qt_tiff(const char *dir, const char *write_tag, const char *read_tag) {
    if (!QImageReader::supportedImageFormats().contains("tiff")) {
        std::fprintf(stderr, "Qt6 tiff plugin not available\n");
        return 1;
    }
    char path_rgba[512], path_gray[512];
    std::snprintf(path_rgba, sizeof(path_rgba), "%s/qt_rgba_%s.tif", dir, write_tag);
    std::snprintf(path_gray, sizeof(path_gray), "%s/qt_gray_%s.tif", dir, write_tag);

    QImage src_rgba(40, 24, QImage::Format_ARGB32_Premultiplied);
    for (int y = 0; y < 24; y++) {
        for (int x = 0; x < 40; x++) {
            src_rgba.setPixelColor(x, y, QColor((x * 7) & 255, (y * 11) & 255, ((x + y) * 5) & 255, 255));
        }
    }
    QImage src_gray(40, 24, QImage::Format_Grayscale8);
    for (int y = 0; y < 24; y++) {
        uint8_t *row = src_gray.scanLine(y);
        for (int x = 0; x < 40; x++) row[x] = static_cast<uint8_t>((x * 9 + y * 5) & 255);
    }

    if (std::strcmp(write_tag, read_tag) == 0) {
        QImageWriter w_rgba(path_rgba, "tiff");
        w_rgba.setCompression(1); // LZW
        w_rgba.setText("Software", "Qt6-TIFF");
        if (!w_rgba.write(src_rgba)) {
            std::fprintf(stderr, "Qt write rgba failed: %s\n", qPrintable(w_rgba.errorString()));
            return 1;
        }
        QImageWriter w_gray(path_gray, "tiff");
        w_gray.setCompression(0);
        if (!w_gray.write(src_gray)) {
            std::fprintf(stderr, "Qt write gray failed: %s\n", qPrintable(w_gray.errorString()));
            return 1;
        }
    }

    QImageReader r_rgba(path_rgba, "tiff");
    QImage got_rgba = r_rgba.read();
    if (got_rgba.isNull()) {
        std::fprintf(stderr, "Qt read rgba failed: %s (%s)\n", path_rgba, qPrintable(r_rgba.errorString()));
        return 1;
    }
    got_rgba = got_rgba.convertToFormat(QImage::Format_ARGB32_Premultiplied);
    for (int y = 0; y < 24; y++) {
        if (std::memcmp(got_rgba.constScanLine(y), src_rgba.constScanLine(y), 40 * 4) != 0) {
            std::fprintf(stderr, "Qt rgba pixel mismatch row=%d (%s)\n", y, path_rgba);
            return 1;
        }
    }

    // Also test in-memory QBuffer (TIFFClientOpen callback I/O via libqtiff.so)
    QByteArray ba;
    QBuffer wbuf(&ba);
    wbuf.open(QIODevice::WriteOnly);
    QImageWriter mw(&wbuf, "tiff");
    mw.setCompression(1);
    if (!mw.write(src_rgba)) {
        std::fprintf(stderr, "Qt mem write failed\n");
        return 1;
    }
    wbuf.close();

    QBuffer rbuf(&ba);
    rbuf.open(QIODevice::ReadOnly);
    QImageReader mr(&rbuf, "tiff");
    QImage mimg = mr.read().convertToFormat(QImage::Format_ARGB32_Premultiplied);
    if (mimg.size() != src_rgba.size() ||
        std::memcmp(mimg.constBits(), src_rgba.constBits(), static_cast<size_t>(src_rgba.sizeInBytes())) != 0) {
        std::fprintf(stderr, "Qt mem roundtrip mismatch\n");
        return 1;
    }

    QImageReader r_gray(path_gray, "tiff");
    QImage got_gray = r_gray.read().convertToFormat(QImage::Format_Grayscale8);
    for (int y = 0; y < 24; y++) {
        if (std::memcmp(got_gray.constScanLine(y), src_gray.constScanLine(y), 40) != 0) {
            std::fprintf(stderr, "Qt gray pixel mismatch row=%d (%s)\n", y, path_gray);
            return 1;
        }
    }
    std::printf("ECOSYS_QT6:write=%s,read=%s,ok=1\n", write_tag, read_tag);
    return 0;
}

int main(int argc, char **argv) {
    QGuiApplication app(argc, argv);
    if (argc < 4) {
        std::fprintf(stderr, "usage: %s <dir> <write_tag> <read_tag>\n", argv[0]);
        return 2;
    }
    return check_qt_tiff(argv[1], argv[2], argv[3]);
}
