(function
  body: (block
    "{"
    (_)* @function.inside
    "}")) @function.around

(test
  body: (block
    "{"
    (_)* @function.inside
    "}")) @function.around

(struct
  "{"
  (_)* @class.inside
  "}") @class.around

(union
  "{"
  (_)* @class.inside
  "}") @class.around

(extern
  "{"
  (_)* @class.inside
  "}") @class.around

(enum
  "{"
  (_)* @class.inside
  "}") @class.around

(trait
  "{"
  (_)* @class.inside
  "}") @class.around

(impl
  "{"
  (_)* @class.inside
  "}") @class.around

(line_comment)+ @comment.around

(block_comment) @comment.around
