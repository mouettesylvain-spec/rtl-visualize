# T31 AST excerpts (stock slang 11.0.405, addr/source fields stripped)

## Class header (apb_seq): base class with specialization text
```json
{
 "name": "apb_seq",
 "kind": "ClassType",
 "source_line": 16,
 "source_column": 9,
 "isAbstract": false,
 "isInterface": false,
 "isFinal": false,
 "baseClass": "6338773979152 uvm_sequence#(6338746832296 apb_item,6338773979568 uvm_pkg::uvm_sequence::REQ)",
 "baseConstructorCall": {
  "source_file_start": "tests/fixtures/uvm_apb/apb_pkg.sv",
  "source_file_end": "tests/fixtures/uvm_apb/apb_pkg.sv",
  "source_line_start": 20,
  "source_line_end": 20,
  "source_column_start": 7,
  "source_column_end": 22,
  "kind": "NewClass",
  "type": "void",
  "constructorCall": {
   "source_file_start": "tests/fixtures/uvm_apb/apb_pkg.sv",
   "source_file_end": "tests/fixtures/uvm_apb/apb_pkg.sv",
   "source_line_start": 20,
   "source_line_end": 20,
   "source_column_start": 7,
   "source_column_end": 22,
   "kind": "Call",
   "type": "void",
   "subroutine": "6338774000056 new",
   "arguments": [
    {
     "source_file_start": "tests/fixtures/uvm_apb/apb_pkg.sv",
     "source_file_end": "tests/fixtures/uvm_apb/apb_pkg.sv",
     "source_line_start": 20,
     "source_line_end": 20,
     "source_column_start": 17,
     "source_column_end": 21,
     "kind": "NamedValue",
     "type": "string",
     "symbol": "6338774013264 name"
    }
   ]
  },
  "isSuperClass": true
 },
 "implements": []
}
```

## type_id alias (apb_agent)
```json
{
 "name": "type_id",
 "kind": "TypeAlias",
 "target": "6338775073808 uvm_component_registry#(6338746943416 apb_agent,\"apb_agent\")"
}
```

## apb_env properties
```
ClassProperty type_name : string
Parameter N : int
ClassProperty master : 6338746943416 apb_agent
ClassProperty snoop : 6338746943416 apb_agent
ClassProperty slaves : 6338746943416 apb_agent$[0:1]
ClassProperty sb : 6338746950432 apb_scoreboard
```

## env.build_phase: type_id::create in for loop with $sformatf (statement 4: Block > ForLoop)
```json
{
 "kind": "Block",
 "blockKind": "Sequential",
 "block": "6338746964576 ",
 "body": {
  "kind": "List",
  "list": [
   {
    "kind": "VariableDeclaration",
    "symbol": "6338746964720 i"
   },
   {
    "kind": "ForLoop",
    "initializers": [],
    "stopExpr": {
     "kind": "BinaryOp",
     "type": "bit",
     "op": "LessThan",
     "left": {
      "kind": "NamedValue",
      "type": "int",
      "symbol": "6338746964720 i"
     },
     "right": {
      "kind": "NamedValue",
      "type": "int",
      "symbol": "6338746963320 N"
     }
    },
    "steps": [
     {
      "kind": "UnaryOp",
      "type": "int",
      "op": "Postincrement",
      "operand": {
       "kind": "NamedValue",
       "type": "int",
       "symbol": "6338746964720 i"
      }
     }
    ],
    "body": {
     "kind": "ExpressionStatement",
     "expr": {
      "kind": "Assignment",
      "type": "6338746943416 apb_agent",
      "left": {
       "kind": "ElementSelect",
       "type": "6338746943416 apb_agent",
       "value": {
        "kind": "NamedValue",
        "type": "6338746943416 apb_agent$[0:1]",
        "symbol": "6338746963776 slaves"
       },
       "selector": {
        "kind": "NamedValue",
        "type": "int",
        "symbol": "6338746964720 i"
       }
      },
      "right": {
       "kind": "Call",
       "type": "6338775074224 uvm_pkg::uvm_component_registry::T",
       "subroutine": "6338775077576 create",
       "arguments": [
        {
         "kind": "Call",
         "type": "string",
         "subroutine": "$sformatf",
         "arguments": [
          {
           "kind": "StringLiteral",
           "type": "bit[71:0]",
           "literal": "slave_%0d"
          },
          {
           "kind": "NamedValue",
           "type": "int",
           "symbol": "6338746964720 i"
          }
         ]
        },
        {
         "kind": "Conversion",
         "type": "6338745253400 uvm_component",
         "operand": {
          "kind": "NamedValue",
          "type": "6338746961232 apb_env",
          "symbol": "6338746964872 this"
         }
        },
        {
         "kind": "Conversion",
         "type": "string",
         "operand": {
          "kind": "StringLiteral",
          "type": "bit[7:0]",
          "literal": ""
         }
        }
       ]
      },
      "isNonBlocking": false
     }
    }
   }
  ]
 }
}
```

## agent.connect_phase: if + seq_item_port.connect(sqr.seq_item_export)
```json
{
 "kind": "Conditional",
 "conditions": [
  {
   "expr": {
    "kind": "BinaryOp",
    "type": "bit",
    "op": "Equality",
    "left": {
     "kind": "Call",
     "type": "6338743271440 uvm_pkg::uvm_active_passive_enum",
     "subroutine": "6338746402992 get_is_active"
    },
    "right": {
     "kind": "NamedValue",
     "type": "6338747068432 uvm_pkg::uvm_active_passive_enum",
     "symbol": "6338747069024 UVM_ACTIVE"
    }
   }
  }
 ],
 "check": "None",
 "ifTrue": {
  "kind": "ExpressionStatement",
  "expr": {
   "kind": "Call",
   "type": "void",
   "subroutine": "6338774689040 connect",
   "thisClass": {
    "kind": "MemberAccess",
    "type": "6338774890960 uvm_seq_item_pull_port#(6338774799592 uvm_pkg::uvm_driver::REQ,6338774799968 uvm_pkg::uvm_driver::RSP)",
    "member": "6338774800144 seq_item_port",
    "value": {
     "kind": "NamedValue",
     "type": "6338746924056 apb_driver",
     "symbol": "6338746945696 drv"
    }
   },
   "arguments": [
    {
     "kind": "Conversion",
     "type": "6338774674472 uvm_pkg::uvm_port_base::this_type",
     "operand": {
      "kind": "MemberAccess",
      "type": "6338774650424 uvm_seq_item_pull_imp#(6338774577816 uvm_pkg::uvm_sequencer::REQ,6338774578192 uvm_pkg::uvm_sequencer::RSP,6338774578368 uvm_pkg::uvm_sequencer::this_type)",
      "member": "6338774581008 seq_item_export",
      "value": {
       "kind": "NamedValue",
       "type": "6338746918560 apb_sequencer",
       "symbol": "6338746945552 sqr"
      }
     }
    }
   ]
  }
 }
}
```

## override_test.build_phase: set_type_override_by_type
```json
{
 "kind": "ExpressionStatement",
 "expr": {
  "kind": "Call",
  "type": "void",
  "subroutine": "6338753604504 set_type_override_by_type",
  "arguments": [
   {
    "kind": "Conversion",
    "type": "6338743532288 uvm_object_wrapper",
    "operand": {
     "kind": "Call",
     "type": "6338746924312 apb_pkg::apb_driver::type_id",
     "subroutine": "6338746924456 get_type"
    }
   },
   {
    "kind": "Conversion",
    "type": "6338743532288 uvm_object_wrapper",
    "operand": {
     "kind": "Call",
     "type": "6338746931104 apb_pkg::apb_err_driver::type_id",
     "subroutine": "6338746931248 get_type"
    }
   },
   {
    "kind": "Conversion",
    "type": "bit",
    "operand": {
     "kind": "IntegerLiteral",
     "type": "int",
     "value": "1",
     "constant": "1"
    },
    "constant": "1'b1"
   }
  ]
 }
}
```

## tb_top initial: uvm_config_db#(virtual apb_if)::set(null,"uvm_test_top.env.*","vif",bus)
```json
{
 "kind": "ExpressionStatement",
 "expr": {
  "kind": "Call",
  "type": "void",
  "subroutine": "6338774859000 set",
  "arguments": [
   {
    "kind": "Conversion",
    "type": "6338745253400 uvm_component",
    "operand": {
     "kind": "NullLiteral",
     "type": "null"
    }
   },
   {
    "kind": "Conversion",
    "type": "string",
    "operand": {
     "kind": "StringLiteral",
     "type": "bit[143:0]",
     "literal": "uvm_test_top.env.*"
    }
   },
   {
    "kind": "Conversion",
    "type": "string",
    "operand": {
     "kind": "StringLiteral",
     "type": "bit[23:0]",
     "literal": "vif"
    }
   },
   {
    "kind": "ArbitrarySymbol",
    "type": "apb_if",
    "symbol": "6338775334016 bus"
   }
  ]
 }
}
```
