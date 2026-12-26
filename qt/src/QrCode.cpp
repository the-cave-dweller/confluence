// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "QrCode.h"

#include <array>
#include <climits>
#include <cstdlib>

// ISO/IEC 18004: byte mode, level H, versions 1 to 40.

namespace {

constexpr int ECC_PER_BLOCK[41] = {0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30,
    30, 30, 30, 30, 30, 30, 30, 30, 30, 30};
constexpr int BLOCKS[41] = {0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66,
    70, 74, 77, 81};

// Modules left for data and correction once the fixed patterns are drawn.
int rawBits(int version)
{
    int bits = (16 * version + 128) * version + 64;
    if (version >= 2) {
        const int marks = version / 7 + 2;
        bits -= (25 * marks - 10) * marks - 55;
        if (version >= 7)
            bits -= 36;
    }
    return bits;
}

int dataBytes(int version)
{
    return rawBits(version) / 8 - ECC_PER_BLOCK[version] * BLOCKS[version];
}

// Product in GF(256) modulo 0x11d.
quint8 times(quint8 a, quint8 b)
{
    int out = 0;
    for (int i = 7; i >= 0; --i) {
        out = (out << 1) ^ ((out >> 7) * 0x11d);
        out ^= ((b >> i) & 1) * a;
    }
    return quint8(out);
}

QByteArray correction(const QByteArray &data, int length)
{
    QByteArray divisor(length, '\0');
    divisor[length - 1] = 1;
    quint8 root = 1;
    for (int i = 0; i < length; ++i) {
        for (int j = 0; j < length; ++j) {
            divisor[j] = char(times(quint8(divisor[j]), root));
            if (j + 1 < length)
                divisor[j] = char(divisor[j] ^ divisor[j + 1]);
        }
        root = times(root, 2);
    }
    QByteArray rest(length, '\0');
    for (const char byte : data) {
        const quint8 factor = quint8(byte ^ rest[0]);
        rest.remove(0, 1);
        rest.append('\0');
        for (int i = 0; i < length; ++i)
            rest[i] = char(rest[i] ^ times(quint8(divisor[i]), factor));
    }
    return rest;
}

class Drawing
{
public:
    explicit Drawing(int version)
        : version_(version)
        , side(17 + 4 * version)
        , dark(side * side, false)
        , fixed_(side * side, false)
    {
        for (int i = 0; i < side; ++i) {
            fix(6, i, i % 2 == 0);
            fix(i, 6, i % 2 == 0);
        }
        finder(3, 3);
        finder(side - 4, 3);
        finder(3, side - 4);
        if (version >= 2) {
            const int marks = version / 7 + 2;
            const int step = version == 32 ? 26 : (version * 4 + marks * 2 + 1) / (marks * 2 - 2) * 2;
            QList<int> places{6};
            for (int i = marks - 2; i >= 0; --i)
                places.append(side - 7 - i * step);
            for (int i = 0; i < marks; ++i)
                for (int j = 0; j < marks; ++j)
                    if (!((i == 0 && j == 0) || (i == 0 && j == marks - 1) || (i == marks - 1 && j == 0)))
                        for (int dy = -2; dy <= 2; ++dy)
                            for (int dx = -2; dx <= 2; ++dx)
                                fix(places[i] + dx, places[j] + dy, std::max(std::abs(dx), std::abs(dy)) != 1);
        }
        format(0);
        if (version >= 7) {
            int rest = version;
            for (int i = 0; i < 12; ++i)
                rest = (rest << 1) ^ ((rest >> 11) * 0x1f25);
            const int bits = version << 12 | rest;
            for (int i = 0; i < 18; ++i) {
                const bool bit = (bits >> i) & 1;
                fix(side - 11 + i % 3, i / 3, bit);
                fix(i / 3, side - 11 + i % 3, bit);
            }
        }
    }

    void fill(const QByteArray &bytes)
    {
        qsizetype bit = 0;
        for (int right = side - 1; right >= 1; right -= 2) {
            if (right == 6)
                right = 5;
            for (int step = 0; step < side; ++step)
                for (int j = 0; j < 2; ++j) {
                    const int x = right - j;
                    const bool up = ((right + 1) & 2) == 0;
                    const int y = up ? side - 1 - step : step;
                    if (!fixed_[y * side + x] && bit < bytes.size() * 8) {
                        dark[y * side + x] = (quint8(bytes[bit >> 3]) >> (7 - (bit & 7))) & 1;
                        ++bit;
                    }
                }
        }
    }

    void mask(int which)
    {
        for (int y = 0; y < side; ++y)
            for (int x = 0; x < side; ++x) {
                bool flip = false;
                switch (which) {
                case 0: flip = (x + y) % 2 == 0; break;
                case 1: flip = y % 2 == 0; break;
                case 2: flip = x % 3 == 0; break;
                case 3: flip = (x + y) % 3 == 0; break;
                case 4: flip = (x / 3 + y / 2) % 2 == 0; break;
                case 5: flip = x * y % 2 + x * y % 3 == 0; break;
                case 6: flip = (x * y % 2 + x * y % 3) % 2 == 0; break;
                case 7: flip = ((x + y) % 2 + x * y % 3) % 2 == 0; break;
                }
                if (flip && !fixed_[y * side + x])
                    dark[y * side + x] = !dark[y * side + x];
            }
    }

    void format(int which)
    {
        // Level H is 10.
        const int kind = 2 << 3 | which;
        int rest = kind;
        for (int i = 0; i < 10; ++i)
            rest = (rest << 1) ^ ((rest >> 9) * 0x537);
        const int bits = (kind << 10 | rest) ^ 0x5412;
        const auto bit = [bits](int i) { return bool((bits >> i) & 1); };
        for (int i = 0; i <= 5; ++i)
            fix(8, i, bit(i));
        fix(8, 7, bit(6));
        fix(8, 8, bit(7));
        fix(7, 8, bit(8));
        for (int i = 9; i < 15; ++i)
            fix(14 - i, 8, bit(i));
        for (int i = 0; i < 8; ++i)
            fix(side - 1 - i, 8, bit(i));
        for (int i = 8; i < 15; ++i)
            fix(8, side - 15 + i, bit(i));
        fix(8, side - 8, true);
    }

    // How hard the drawing is to read: runs of a colour, blocks, shapes like
    // a finder and an uneven balance.
    int penalty() const
    {
        int out = 0, total = 0;
        static constexpr std::array<bool, 11> shape{true, false, true, true, true, false, true, false, false, false, false};
        for (int turned = 0; turned < 2; ++turned)
            for (int a = 0; a < side; ++a) {
                int run = 0;
                bool color = false;
                for (int b = 0; b < side; ++b) {
                    const bool now = at(turned, a, b);
                    if (b == 0 || now != color) {
                        color = now;
                        run = 1;
                    } else if (++run == 5) {
                        out += 3;
                    } else if (run > 5) {
                        ++out;
                    }
                    if (b + 11 <= side) {
                        bool ahead = true, back = true;
                        for (int k = 0; k < 11; ++k) {
                            ahead &= at(turned, a, b + k) == shape[k];
                            back &= at(turned, a, b + k) == shape[10 - k];
                        }
                        out += 40 * (ahead + back);
                    }
                }
            }
        for (int y = 0; y < side; ++y)
            for (int x = 0; x < side; ++x) {
                const bool c = dark[y * side + x];
                total += c;
                if (x + 1 < side && y + 1 < side && c == dark[y * side + x + 1] && c == dark[(y + 1) * side + x] && c == dark[(y + 1) * side + x + 1])
                    out += 3;
            }
        return out + std::abs(total * 20 - side * side * 10) / (side * side) * 10;
    }

private:
    bool at(int turned, int a, int b) const { return turned ? dark[b * side + a] : dark[a * side + b]; }

    void fix(int x, int y, bool on)
    {
        dark[y * side + x] = on;
        fixed_[y * side + x] = true;
    }

    void finder(int cx, int cy)
    {
        for (int dy = -4; dy <= 4; ++dy)
            for (int dx = -4; dx <= 4; ++dx) {
                const int x = cx + dx, y = cy + dy, ring = std::max(std::abs(dx), std::abs(dy));
                if (x >= 0 && x < side && y >= 0 && y < side)
                    fix(x, y, ring != 2 && ring != 4);
            }
    }

    int version_;

public:
    int side;
    QList<bool> dark;

private:
    QList<bool> fixed_;
};

} // namespace

QrCode QrCode::of(const QByteArray &data)
{
    int version = 1;
    const auto needed = [&] { return 4 + (version < 10 ? 8 : 16) + data.size() * 8; };
    while (version <= 40 && needed() > dataBytes(version) * 8)
        ++version;
    if (version > 40)
        return {};

    // Mode, length, data, terminator and padding.
    QList<bool> bits;
    const auto put = [&bits](int value, int count) {
        for (int i = count - 1; i >= 0; --i)
            bits.append((value >> i) & 1);
    };
    put(4, 4);
    put(int(data.size()), version < 10 ? 8 : 16);
    for (const char byte : data)
        put(quint8(byte), 8);
    const qsizetype room = dataBytes(version) * 8;
    put(0, int(std::min<qsizetype>(4, room - bits.size())));
    put(0, int((8 - bits.size() % 8) % 8));
    for (int pad = 0xec; bits.size() < room; pad ^= 0xec ^ 0x11)
        put(pad, 8);
    QByteArray bytes(bits.size() / 8, '\0');
    for (qsizetype i = 0; i < bits.size(); ++i)
        if (bits[i])
            bytes[i >> 3] = char(bytes[i >> 3] | (1 << (7 - (i & 7))));

    // Split in blocks, each with its correction, and interleaved.
    const int blocks = BLOCKS[version], ecc = ECC_PER_BLOCK[version], raw = rawBits(version) / 8;
    const int shortBlocks = blocks - raw % blocks, shortData = raw / blocks - ecc;
    QList<QByteArray> parts, fixes;
    for (int i = 0, from = 0; i < blocks; ++i) {
        const int length = shortData + (i < shortBlocks ? 0 : 1);
        parts.append(bytes.mid(from, length));
        fixes.append(correction(parts.last(), ecc));
        from += length;
    }
    QByteArray all;
    for (int i = 0; i <= shortData; ++i)
        for (const QByteArray &part : std::as_const(parts))
            if (i < part.size())
                all.append(part[i]);
    for (int i = 0; i < ecc; ++i)
        for (const QByteArray &fix : std::as_const(fixes))
            all.append(fix[i]);

    Drawing plain(version);
    plain.fill(all);
    QrCode best;
    int least = INT_MAX;
    for (int which = 0; which < 8; ++which) {
        Drawing masked = plain;
        masked.mask(which);
        masked.format(which);
        if (const int penalty = masked.penalty(); penalty < least) {
            least = penalty;
            best = {masked.side, masked.dark};
        }
    }
    return best;
}
