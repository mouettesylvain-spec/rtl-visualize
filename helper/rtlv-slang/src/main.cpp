// rtlv-slang: the AST-JSON subset of slang's own driver (tools/driver/slang_main.cpp,
// MIT, Michael Popoloski) with the same flow, diagnostics and exit codes, writing
// compact JSON. Wide integers are elided by elide.cpp (ADR-0010).
#include <fmt/format.h>
#include <fstream>
#include <iostream>

#include "slang/analysis/AnalysisManager.h"
#include "slang/ast/ASTSerializer.h"
#include "slang/ast/Compilation.h"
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
constexpr int RtlvProtocol = 1;

std::ostream& openOutput(const std::string& fileName, std::ofstream& file) {
    if (fileName == "-")
        return std::cout;
    file.open(fileName);
    file.exceptions(std::ios::failbit | std::ios::badbit);
    return file;
}

void printASTJson(Compilation& compilation, const std::string& fileName,
                  const std::vector<std::string>& scopes, bool includeSourceInfo,
                  bool detailedTypes) {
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
        serializer.serialize(compilation.getRoot());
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
            if (auto sym = compilation.getRoot().lookupName(scopeName)) {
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
                printASTJson(*compilation, *astJsonFile, astJsonScopes, includeSourceInfo == true,
                             detailedTypes == true);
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
