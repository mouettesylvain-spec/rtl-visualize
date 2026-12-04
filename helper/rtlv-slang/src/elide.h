// Canonical form for wide integer constants in AST JSON (ADR-0010).
#pragma once

#include <string>

#include "slang/numeric/ConstantValue.h"

namespace rtlv {

/// Integers strictly wider than this are elided.
inline constexpr slang::bitwidth_t ElideAboveBits = 1024;

/// `<width>'helided:<16 hex>` (`'shelided:` if signed); the hex is FNV-1a 64 over the
/// `width` bit characters (`0 1 x z`), MSB first.
std::string elidedForm(const slang::SVInt& value);

} // namespace rtlv

/// Stands in for `ConstantValue::toString` inside slang's ASTSerializer (see
/// redirect.cmake). A non-static member function and this free function with an
/// explicit object parameter have the same calling convention in the Itanium ABI.
std::string rtlvConstantToString(const slang::ConstantValue* self,
                                 slang::bitwidth_t abbreviateThresholdBits, bool exactUnknowns,
                                 bool useAssignmentPatterns) asm("rtlv_constant_to_string");
