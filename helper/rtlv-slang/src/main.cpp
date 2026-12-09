// rtlv-slang: the AST-JSON subset of slang's own driver (tools/driver/slang_main.cpp,
// MIT, Michael Popoloski) with the same flow, diagnostics and exit codes, writing
// compact JSON. Wide integers are elided by elide.cpp (ADR-0010).
#include <algorithm>
#include <fmt/format.h>
#include <fstream>
#include <iostream>

#include "slang/analysis/AnalysisManager.h"
#include "slang/ast/ASTSerializer.h"
#include "slang/ast/Compilation.h"
#include "slang/ast/Expression.h"
#include "slang/ast/symbols/AttributeSymbol.h"
#include "slang/ast/symbols/CompilationUnitSymbols.h"
#include "slang/driver/Driver.h"
#include "slang/text/Json.h"
#include "slang/util/TimeTrace.h"
#include "slang/util/VersionInfo.h"

using namespace slang;
using namespace slang::ast;
using namespace slang::driver;

namespace {

/// Bump when the command line or the JSON the frontend relies on changes.
/// 2 (T33): `--rtlv-skip-package NAME`; package names in `--ast-json-scope`.
constexpr int RtlvProtocol = 2;

std::ostream& openOutput(const std::string& fileName, std::ofstream& file) {
    if (fileName == "-")
        return std::cout;
    file.open(fileName);
    file.exceptions(std::ios::failbit | std::ios::badbit);
    return file;
}

using SkipSet = std::vector<std::string>;

bool skipped(const Symbol& member, const SkipSet& skip) {
    return member.kind == SymbolKind::Package &&
           std::find(skip.begin(), skip.end(), member.name) != skip.end();
}

/// The root or a compilation unit as ASTSerializer writes it (ASTSerializer.cpp, the
/// symbol branch of `visit`), with the packages in `skip` left out of `members`.
void serializeFiltered(ASTSerializer& serializer, Compilation& compilation, const Symbol& symbol,
                       const SkipSet& skip, bool includeSourceInfo) {
    serializer.startObject();
    serializer.write("name", symbol.name);
    serializer.write("kind", toString(symbol.kind));
    if (includeSourceInfo && symbol.location && symbol.location != SourceLocation::NoLocation) {
        if (auto sm = compilation.getSourceManager()) {
            serializer.write("source_file", sm->getFileName(symbol.location));
            serializer.write("source_line", sm->getLineNumber(symbol.location));
            serializer.write("source_column", sm->getColumnNumber(symbol.location));
        }
    }
    serializer.write("addr", uintptr_t(&symbol));

    auto attributes = compilation.getAttributes(symbol);
    if (!attributes.empty()) {
        serializer.startArray("attributes");
        for (auto attr : attributes)
            serializer.serialize(*attr);
        serializer.endArray();
    }

    auto& scope = *symbol.as_if<Scope>();
    if (!scope.empty()) {
        serializer.startArray("members");
        for (auto& member : scope.members()) {
            if (skipped(member, skip))
                continue;
            if (member.kind == SymbolKind::CompilationUnit)
                serializeFiltered(serializer, compilation, member, skip, includeSourceInfo);
            else
                serializer.serialize(member, /* inMembersArray */ true);
        }

        auto& ddm = compilation.getDefaultDisableMap();
        if (auto it = ddm.find(&scope); it != ddm.end()) {
            serializer.startObject();
            serializer.write("kind", "defaultDisable"sv);
            serializer.write("expr", *it->second);
            serializer.endObject();
        }
        serializer.endArray();
    }
    serializer.endObject();
}

void printASTJson(Compilation& compilation, const std::string& fileName,
                  const std::vector<std::string>& scopes, const SkipSet& skip,
                  bool includeSourceInfo, bool detailedTypes) {
    std::ofstream fileStream;
    std::ostream& out = openOutput(fileName, fileStream);

    // One writer for the whole run, flushed after each top-level value (as stock).
    JsonWriter writer;
    writer.setPrettyPrint(false);

    ASTSerializer serializer(compilation, writer);
    serializer.setIncludeSourceInfo(includeSourceInfo);
    serializer.setDetailedTypeInfo(detailedTypes);
    serializer.setTryConstantFold(false);

    if (scopes.empty()) {
        serializer.startObject();
        serializer.writeProperty("design");
        if (skip.empty())
            serializer.serialize(compilation.getRoot());
        else
            serializeFiltered(serializer, compilation, compilation.getRoot(), skip,
                              includeSourceInfo);
        writer.flushTo(out);

        serializer.writeProperty("definitions");
        serializer.startArray();
        for (auto def : compilation.getDefinitions()) {
            serializer.serialize(*def);
            writer.flushTo(out);
        }
        serializer.endArray();
        serializer.endObject();
    }
    else {
        for (auto& scopeName : scopes) {
            const Symbol* sym = compilation.getRoot().lookupName(scopeName);
            // stock slang resolves instance paths only; a package is looked up by name
            if (!sym)
                sym = compilation.getPackage(scopeName);
            if (sym) {
                serializer.serialize(*sym);
                writer.flushTo(out);
            }
        }
    }

    // flushTo drops the separator that trails the last value. Do not use writeNewLine:
    // in compact mode it would strand that comma in front of the newline (invalid JSON).
    writer.flushTo(out);
    out << '\n';
    out.flush();
}

void printTimeStats(const std::string& fileName) {
    std::ofstream fileStream;
    std::ostream& out = openOutput(fileName, fileStream);
    out << fmt::format("{{\n"
                       "  \"parse_time_us\": {},\n"
                       "  \"elaborate_time_us\": {},\n"
                       "  \"analysis_time_us\": {},\n"
                       "  \"serialize_time_us\": {},\n"
                       "  \"peak_memory_bytes\": {}\n"
                       "}}\n",
                       TimeTrace::getDurationForKey("parseAllSources"),
                       TimeTrace::getDurationForKey("elaboration"),
                       TimeTrace::getDurationForKey("semanticAnalysis"),
                       TimeTrace::getDurationForKey("astSerialization"),
                       OS::getPeakMemoryBytes());
}

int driverMain(int argc, char** argv) {
    SLANG_TRY {
        OS::setupConsole();
        OS::tryEnableColors();

        Driver driver;
        driver.addStandardArgs();

        std::optional<bool> showHelp;
        std::optional<bool> showVersion;
        std::optional<bool> quiet;
        driver.cmdLine.add("-h,--help", showHelp, "Display available options");
        driver.cmdLine.add("--version", showVersion, "Display version information and exit");
        driver.cmdLine.add("-q,--quiet", quiet, "Suppress non-essential output");

        std::optional<bool> disableAnalysis;
        driver.cmdLine.add("--disable-analysis", disableAnalysis,
                           "Disables post-elaboration analysis passes,"
                           "which prevents some diagnostics from being issued");

        std::optional<std::string> astJsonFile;
        driver.cmdLine.add(
            "--ast-json", astJsonFile,
            "Dump the compiled AST in JSON format to the specified file, or '-' for stdout",
            "<file>", CommandLineFlags::FilePath);

        std::vector<std::string> astJsonScopes;
        driver.cmdLine.add("--ast-json-scope", astJsonScopes,
                           "When dumping AST to JSON, include only the scopes specified by the "
                           "given hierarchical paths",
                           "<path>");

        std::vector<std::string> skipPackages;
        driver.cmdLine.add("--rtlv-skip-package", skipPackages,
                           "Leave the package with this name out of the AST JSON (rtlv)",
                           "<name>");

        std::optional<bool> includeSourceInfo;
        driver.cmdLine.add("--ast-json-source-info", includeSourceInfo,
                           "When dumping AST to JSON, include source line and file information");

        std::optional<bool> detailedTypes;
        driver.cmdLine.add("--ast-json-detailed-types", detailedTypes,
                           "When dumping AST to JSON, expand out all type information");

        std::optional<std::string> timeStats;
        driver.cmdLine.add("--time-stats", timeStats,
                           "Output a summary of compilation stage timings and peak memory usage "
                           "to the given file as JSON, or '-' for stdout",
                           "<path>");

        if (!driver.parseCommandLine(argc, argv))
            return 1;

        if (showHelp == true) {
            OS::print(fmt::format("{}", driver.cmdLine.getHelpText("rtlv-slang AST dumper")));
            return 0;
        }

        if (showVersion == true) {
            OS::print(fmt::format("slang version {}\nrtlv protocol {}\n",
                                  VersionInfo::getVersionString(), RtlvProtocol));
            return 0;
        }

        if (!driver.processOptions())
            return 2;

        if (timeStats)
            TimeTrace::initialize();

        auto runStages = [&]() {
            bool ok = true;
            {
                TimeTraceScope timeScope("parseAllSources"sv, ""sv);
                ok = driver.parseAllSources();
            }

            driver.optionallyWriteDepFiles();

            std::unique_ptr<Compilation> compilation;
            {
                TimeTraceScope timeScope("elaboration"sv, ""sv);
                compilation = driver.createCompilation();
                driver.reportCompilation(*compilation, quiet == true);
            }

            std::unique_ptr<analysis::AnalysisManager> analysisManager;
            if (!disableAnalysis.value_or(false)) {
                TimeTraceScope timeScope("semanticAnalysis"sv, ""sv);
                analysisManager = driver.runAnalysis(*compilation);
            }

            ok &= driver.reportDiagnostics(quiet == true);

            if (astJsonFile) {
                TimeTraceScope timeScope("astSerialization"sv, ""sv);
                printASTJson(*compilation, *astJsonFile, astJsonScopes, skipPackages,
                             includeSourceInfo == true, detailedTypes == true);
            }
            return ok;
        };

        bool ok = true;
        SLANG_TRY {
            ok = runStages();
        }
        SLANG_CATCH(const std::exception& e) {
            SLANG_REPORT_EXCEPTION(e, "internal compiler error: {}\n");
            return 4;
        }

        if (timeStats)
            printTimeStats(*timeStats);

        return ok ? 0 : 5;
    }
    SLANG_CATCH(const std::exception& e) {
        SLANG_REPORT_EXCEPTION(e, "{}\n");
    }
    return 6;
}

} // namespace

int main(int argc, char** argv) {
    return driverMain(argc, argv);
}
