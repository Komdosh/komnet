function unwrap(result) {
  if (result.error) throw Object.assign(new Error(result.error.message), result.error);
  return result.value;
}
function call(name, ...args) {
  return unwrap(native.invoke('@LIB@', name, JSON.stringify(args)));
}

async function invoke(name, ...args) {
  return unwrap(await native.invokeAsync('@LIB@', name, JSON.stringify(args)));
}
