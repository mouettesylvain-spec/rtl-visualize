#include "elide.h"

#include <cstdint>
#include <fmt/format.h>

using namespace slang;

namespace rtlv {

std::string elidedForm(const SVInt& value) {
    const bitwidth_t width = value.getBitWidth();
    uint64_t hash = 0xcbf29ce484222325ull;
    for (bitwidth_t i = width; i-- > 0;) {
        const logic_t bit = value[int32_t(i)];
        char c;
        if (!bit.isUnknown())
            c = bool(bit) ? '1' : '0';
        else
            c = exactlyEqual(bit, logic_t::z) ? 'z' : 'x';
        hash ^= uint64_t(static_cast<unsigned char>(c));
        hash *= 0x100000001b3ull;
    }
    return fmt::format("{}'{}helided:{:016x}", width, value.isSigned() ? "s" : "", hash);
}

namespace {

bool hasWide(const ConstantValue& cv) {
    if (cv.isInteger())
        return cv.integer().getBitWidth() > ElideAboveBits;
    if (cv.isUnpacked()) {
        for (auto& element : cv.elements()) {
            if (hasWide(element))
                return true;
        }
    }
    else if (cv.isQueue()) {
        for (auto& element : *cv.queue()) {
            if (hasWide(element))
                return true;
        }
    }
    else if (cv.isMap()) {
        for (auto& [key, val] : *cv.map()) {
            if (hasWide(key) || hasWide(val))
                return true;
        }
        return hasWide(cv.map()->defaultValue);
    }
    else if (cv.isUnion()) {
        return hasWide(cv.unionVal()->value);
    }
    return false;
}

} // namespace
} // namespace rtlv

std::string rtlvConstantToString(const ConstantValue* self, bitwidth_t threshold,
                                 bool exactUnknowns, bool patterns) {
    const ConstantValue& cv = *self;
    // Everything without a wide integer inside is printed by slang itself.
    if (!rtlv::hasWide(cv))
        return cv.toString(threshold, exactUnknowns, patterns);

    if (cv.isInteger())
        return rtlv::elidedForm(cv.integer());

    auto sub = [&](const ConstantValue& v) {
        return rtlvConstantToString(&v, threshold, exactUnknowns, patterns);
    };

    // Containers mirror the punctuation of slang's ConstantValue::toString.
    if (cv.isUnion()) {
        auto& u = cv.unionVal();
        if (!u->activeMember)
            return "(unset)";
        return fmt::format("({}) {}", *u->activeMember, sub(u->value));
    }

    std::string out = patterns ? "'{" : "[";
    bool trailingComma = false;
    auto add = [&](const std::string& item) {
        out += item;
        out += ',';
        trailingComma = true;
    };

    if (cv.isUnpacked()) {
        for (auto& element : cv.elements())
            add(sub(element));
    }
    else if (cv.isQueue()) {
        for (auto& element : *cv.queue())
            add(sub(element));
    }
    else {
        auto& map = cv.map();
        for (auto& [key, val] : *map)
            add(sub(key) + ":" + sub(val));
        if (map->defaultValue) {
            out += "default:" + sub(map->defaultValue);
            trailingComma = false;
        }
    }

    if (trailingComma)
        out.pop_back();
    out += patterns ? "}" : "]";
    return out;
}
