# Extract ASTSerializer.cpp.o from libsvlang.a and rename its reference to SYM.
# Fails loudly if slang's layout changed (LTO, unity build, renamed signature).
foreach(var AR NM OBJCOPY LIB SYM ORIG OUT)
  if(NOT DEFINED ${var})
    message(FATAL_ERROR "redirect.cmake: ${var} not set")
  endif()
endforeach()
execute_process(COMMAND "${AR}" p "${LIB}" ASTSerializer.cpp.o
  OUTPUT_FILE "${ORIG}" RESULT_VARIABLE rc)
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "cannot extract ASTSerializer.cpp.o from ${LIB}")
endif()
execute_process(COMMAND "${NM}" --undefined-only "${ORIG}"
  OUTPUT_VARIABLE undefined RESULT_VARIABLE rc)
string(FIND "${undefined}" " U ${SYM}\n" found)
if(NOT rc EQUAL 0 OR found EQUAL -1)
  message(FATAL_ERROR "ASTSerializer.cpp.o has no external reference to ${SYM}; "
    "wide-literal elision cannot be installed for this slang build")
endif()
execute_process(COMMAND "${OBJCOPY}" "--redefine-sym=${SYM}=rtlv_constant_to_string"
  "${ORIG}" "${OUT}" RESULT_VARIABLE rc)
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "objcopy failed")
endif()
