// The part of the Acrobat forms API that real forms use, for the sandboxed
// engine of pdf_formjs. Written from the public Acrobat JavaScript API
// reference (field object, event object, util, the AF... functions); no
// Adobe code.
//
// The host passes the state of the form in as JSON and gets the result back
// as JSON (__commit). Nothing here can reach outside the engine.
"use strict";

var __fields = {};      // name -> { value, kind, readonly, required, display, options, exports, scripts }
var __changed = {};     // names whose value a script set
var __props = {};       // name -> { property: value } set by scripts
var __alerts = [];
var __log = [];
var event = {};

function __isNumeric(s) {
  return /^[+-]?(\d+([.,]\d*)?|[.,]\d+)$/.test(String(s).trim());
}

function AFMakeNumber(v) {
  if (typeof v === "number") return isFinite(v) ? v : null;
  if (typeof v === "boolean") return v ? 1 : 0;
  if (v === null || v === undefined) return null;
  var s = String(v).trim();
  if (s === "") return 0;
  if (!__isNumeric(s)) return null;
  return Number(s.replace(",", "."));
}

function __round(v) {
  // Sums of decimals without the binary tail (0.1 + 0.2).
  return Number(Number(v).toPrecision(15));
}

function __Field(name) {
  this.__name = name;
}
__Field.prototype = {
  get name() { return this.__name; },
  get type() {
    var k = __fields[this.__name].kind;
    return k === "pushbutton" ? "button" : k === "radio" ? "radiobutton" : k;
  },
  get value() {
    var f = __fields[this.__name];
    var v = f.value;
    if (f.kind === "text" || f.kind === "combobox" || f.kind === "listbox") {
      if (typeof v === "string" && v.trim() !== "" && __isNumeric(v) && v.indexOf(",") < 0) return Number(v);
    }
    return v;
  },
  set value(v) {
    var f = __fields[this.__name];
    var s = v === null || v === undefined ? "" : typeof v === "number" ? String(__round(v)) : String(v);
    if (f.value !== s) {
      f.value = s;
      __changed[this.__name] = true;
    }
  },
  get valueAsString() { return String(__fields[this.__name].value); },
  get defaultValue() { return __fields[this.__name].defaultValue || ""; },
  get readonly() { return !!__fields[this.__name].readonly; },
  set readonly(v) { __set(this.__name, "readonly", !!v); },
  get required() { return !!__fields[this.__name].required; },
  set required(v) { __set(this.__name, "required", !!v); },
  get display() { return __fields[this.__name].display || 0; },
  set display(v) { __set(this.__name, "display", Number(v) || 0); },
  get hidden() { return (__fields[this.__name].display || 0) === 1; },
  set hidden(v) { __set(this.__name, "display", v ? 1 : 0); },
  get fillColor() { return __fields[this.__name].fillColor || ["T"]; },
  set fillColor(v) { __set(this.__name, "fillColor", v); },
  get textColor() { return __fields[this.__name].textColor || ["G", 0]; },
  set textColor(v) { __set(this.__name, "textColor", v); },
  get numItems() { return (__fields[this.__name].options || []).length; },
  get exportValues() { return __fields[this.__name].exports || []; },
  getItemAt: function (i, exportValue) {
    var f = __fields[this.__name];
    var list = exportValue === false ? f.options : f.exports;
    return (list || [])[i < 0 ? (list || []).length - 1 : i];
  },
  setItems: function (items) {
    var f = __fields[this.__name];
    f.options = [];
    f.exports = [];
    for (var i = 0; i < items.length; i++) {
      var pair = Array.isArray(items[i]) ? items[i] : [items[i], items[i]];
      f.options.push(String(pair[0]));
      f.exports.push(String(pair[1]));
    }
    __set(this.__name, "items", items);
  },
  isBoxChecked: function () { return __fields[this.__name].value !== "Off" && __fields[this.__name].value !== ""; },
  checkThisBox: function (i, on) {
    var f = __fields[this.__name];
    this.value = on === false ? "Off" : (f.exports && f.exports[i || 0]) || "Yes";
  },
  getArray: function () {
    var out = [], prefix = this.__name + ".";
    for (var n in __fields) if (n === this.__name || n.indexOf(prefix) === 0) out.push(new __Field(n));
    return out;
  },
  setFocus: function () {},
  setAction: function () {},
  buttonSetCaption: function () {},
  toString: function () { return "[object Field]"; }
};

function __set(name, prop, v) {
  __fields[name][prop] = v;
  (__props[name] = __props[name] || {})[prop] = v;
}

function getField(name) {
  name = String(name);
  if (__fields.hasOwnProperty(name)) return new __Field(name);
  // A parent of fields: its children as an array, a value none.
  var prefix = name + ".", any = false;
  for (var n in __fields) if (n.indexOf(prefix) === 0) { any = true; break; }
  if (!any) return null;
  var parent = new __Field(name);
  __fields[name] = __fields[name] || { value: "", kind: "parent" };
  return parent;
}

var __doc = {
  getField: getField,
  get numFields() { return Object.keys(__fields).length; },
  getNthFieldName: function (i) { return Object.keys(__fields)[i]; },
  calculateNow: function () {},
  resetForm: function (names) {
    var list = names ? (Array.isArray(names) ? names : [names]) : Object.keys(__fields);
    for (var i = 0; i < list.length; i++) {
      var f = getField(list[i]);
      if (f) f.value = f.defaultValue;
    }
  },
  calculate: true,
  dirty: false
};

var app = {
  alert: function (m) {
    __alerts.push(String(m && typeof m === "object" ? m.cMsg : m));
    return 1;
  },
  beep: function () {},
  viewerType: "Docura",
  viewerVersion: 11,
  platform: "WIN",
  language: "ENU",
  formsVersion: 11
};
var console = {
  println: function (m) { __log.push(String(m)); },
  show: function () {},
  hide: function () {},
  clear: function () {}
};
var color = {
  transparent: ["T"], black: ["G", 0], white: ["G", 1], red: ["RGB", 1, 0, 0], green: ["RGB", 0, 1, 0], blue: ["RGB", 0, 0, 1],
  cyan: ["CMYK", 1, 0, 0, 0], magenta: ["CMYK", 0, 1, 0, 0], yellow: ["CMYK", 0, 0, 1, 0], dkGray: ["G", 0.25], gray: ["G", 0.5], ltGray: ["G", 0.75],
  equal: function (a, b) { return String(a) === String(b); }
};
var display = { visible: 0, hidden: 1, noPrint: 2, noView: 3 };
var border = { s: "solid", b: "beveled", d: "dashed", i: "inset", u: "underline" };

// ---------- Numbers ----------

function __group(digits, sep) {
  return sep ? digits.replace(/\B(?=(\d{3})+(?!\d))/g, sep) : digits;
}

/** sepStyle: 0 "1,234.56", 1 "1234.56", 2 "1.234,56", 3 "1234,56", 4 "1'234.56". */
function __number(v, nDec, sepStyle) {
  var s = Math.abs(v).toFixed(Math.max(0, Math.min(nDec, 20)));
  var parts = s.split(".");
  var thousand = ["," , "", ".", "", "'"][sepStyle] || "";
  var point = sepStyle === 2 || sepStyle === 3 ? "," : ".";
  return __group(parts[0], thousand) + (parts[1] ? point + parts[1] : "");
}

function AFNumber_Format(nDec, sepStyle, negStyle, currStyle, strCurrency, bCurrencyPrepend) {
  if (event.value === "" || event.value === null || event.value === undefined) return;
  var v = AFMakeNumber(event.value);
  if (v === null) { event.value = ""; return; }
  // Rounded to nothing is not negative.
  var negative = v < 0 && Number(Math.abs(v).toFixed(nDec)) !== 0;
  var text = __number(v, nDec, sepStyle);
  var cur = strCurrency || "";
  text = bCurrencyPrepend ? cur + text : text + cur;
  if (negative) {
    if (negStyle === 2 || negStyle === 3) text = "(" + text + ")";
    else if (negStyle === 0) text = "-" + text;
  }
  if (negStyle === 1 || negStyle === 3) __set(event.target.name, "textColor", negative ? color.red : color.black);
  event.value = text;
}

function __numberKeystroke(sepStyle) {
  if (!event.willCommit) return;
  var s = String(event.value).trim();
  if (s === "") return;
  var comma = sepStyle === 2 || sepStyle === 3;
  var plain = comma ? s.replace(/[.'\s]/g, "").replace(",", ".") : s.replace(/[,'\s]/g, "");
  if (!/^[+-]?(\d+(\.\d*)?|\.\d+)$/.test(plain)) {
    app.alert("The value entered does not match the format of the field [ " + event.target.name + " ]");
    event.rc = false;
    return;
  }
  event.value = plain;
}
function AFNumber_Keystroke(nDec, sepStyle) { __numberKeystroke(sepStyle); }

function AFPercent_Format(nDec, sepStyle, bPercentPrepend) {
  if (event.value === "") return;
  var v = AFMakeNumber(event.value);
  if (v === null) { event.value = ""; return; }
  var text = (v < 0 ? "-" : "") + __number(v * 100, nDec, sepStyle);
  event.value = bPercentPrepend ? "%" + text : text + "%";
}
function AFPercent_Keystroke(nDec, sepStyle) { __numberKeystroke(sepStyle); }

function AFRange_Validate(bGreaterThan, nGreaterThan, bLessThan, nLessThan) {
  if (event.value === "") return;
  var v = AFMakeNumber(event.value);
  var low = bGreaterThan && !(v !== null && v >= nGreaterThan);
  var high = bLessThan && !(v !== null && v <= nLessThan);
  if (!low && !high) return;
  var msg = bGreaterThan && bLessThan
    ? "Invalid value: must be greater than or equal to " + nGreaterThan + " and less than or equal to " + nLessThan + "."
    : bGreaterThan ? "Invalid value: must be greater than or equal to " + nGreaterThan + "."
    : "Invalid value: must be less than or equal to " + nLessThan + ".";
  app.alert(msg);
  event.rc = false;
}

function AFMakeArrayFromList(list) {
  if (typeof list !== "string") return list;
  return list.split(/\s*,\s*/);
}

function AFSimple(cFunction, a, b) {
  a = 1 * a;
  b = 1 * b;
  switch (cFunction) {
    case "AVG":
    case "SUM": return a + b;
    case "PRD": return a * b;
    case "MIN": return Math.min(a, b);
    case "MAX": return Math.max(a, b);
  }
  return a;
}

function AFSimple_Calculate(cFunction, cFields) {
  var names = AFMakeArrayFromList(cFields);
  var value = cFunction === "PRD" ? 1 : 0, n = 0;
  for (var i = 0; i < names.length; i++) {
    var f = getField(names[i]);
    if (!f) continue;
    var list = f.getArray();
    for (var j = 0; j < list.length; j++) {
      var v = AFMakeNumber(list[j].value);
      if (v === null) v = 0;
      if (n === 0 && (cFunction === "MIN" || cFunction === "MAX")) value = v;
      n++;
      value = AFSimple(cFunction, value, v);
    }
  }
  if (cFunction === "AVG" && n > 0) value /= n;
  event.value = __round(value);
}

function AFMergeChange(e) {
  e = e || event;
  return String(e.value);
}

// ---------- Dates and times ----------

var __months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
var __days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
// Month names as typed, English and German, by their first three letters.
var __monthKeys = { jan: 0, feb: 1, mar: 2, "mär": 2, mrz: 2, apr: 3, may: 4, mai: 4, jun: 5, jul: 6, aug: 7, sep: 8, oct: 9, okt: 9, nov: 10, dec: 11, dez: 11 };
var __dateFormats = ["m/d", "m/d/yy", "mm/dd/yy", "mm/yy", "d-mmm", "d-mmm-yy", "dd-mmm-yy", "yy-mm-dd", "mmm-yy", "mmmm-yy", "mmm d, yyyy", "mmmm d, yyyy", "m/d/yy h:MM tt", "m/d/yy HH:MM"];
var __timeFormats = ["HH:MM", "h:MM tt", "HH:MM:ss", "h:MM:ss tt"];
var __token = /mmmm|mmm|mm|m|dddd|ddd|dd|d|yyyy|yy|HH|H|hh|h|MM|M|ss|s|tt|t|\\./g;

function __pad(n, w) {
  var s = String(n);
  while (s.length < w) s = "0" + s;
  return s;
}

function __printd(format, d) {
  if (typeof format === "number") format = ["yyyy/mm/dd HH:MM:ss", "yyyy.mm.dd HH:MM:ss", "m/d/yy h:MM:ss tt"][format] || "yyyy/mm/dd";
  return String(format).replace(__token, function (t) {
    var h = d.getHours();
    switch (t) {
      case "mmmm": return __months[d.getMonth()];
      case "mmm": return __months[d.getMonth()].slice(0, 3);
      case "mm": return __pad(d.getMonth() + 1, 2);
      case "m": return String(d.getMonth() + 1);
      case "dddd": return __days[d.getDay()];
      case "ddd": return __days[d.getDay()].slice(0, 3);
      case "dd": return __pad(d.getDate(), 2);
      case "d": return String(d.getDate());
      case "yyyy": return __pad(d.getFullYear(), 4);
      case "yy": return __pad(d.getFullYear() % 100, 2);
      case "HH": return __pad(h, 2);
      case "H": return String(h);
      case "hh": return __pad(h % 12 || 12, 2);
      case "h": return String(h % 12 || 12);
      case "MM": return __pad(d.getMinutes(), 2);
      case "M": return String(d.getMinutes());
      case "ss": return __pad(d.getSeconds(), 2);
      case "s": return String(d.getSeconds());
      case "tt": return h < 12 ? "am" : "pm";
      case "t": return h < 12 ? "a" : "p";
    }
    return t.charAt(1);
  });
}

/** A date from text written in `format` (or close to it); null if there is
 * no such date. */
function __scand(format, text) {
  text = String(text).trim();
  if (text === "") return null;
  var tokens = String(format).match(/mmmm|mmm|mm|m|dddd|ddd|dd|d|yyyy|yy|HH|H|hh|h|MM|M|ss|s|tt|t/g) || [];
  tokens = tokens.filter(function (t) { return t.charAt(0) !== "d" || t.length <= 2; });
  var parts = text.match(/\d+|[A-Za-z\u00C0-\u024F]+/g) || [];
  // "24122026" for "ddmmyyyy": cut the digits as the format says.
  if (parts.length === 1 && /^\d+$/.test(parts[0]) && tokens.length > 1) {
    var digits = parts[0], cut = [], at = 0;
    for (var c = 0; c < tokens.length; c++) {
      var w = tokens[c] === "yyyy" ? 4 : 2;
      cut.push(digits.slice(at, at + w));
      at += w;
    }
    if (at === digits.length) parts = cut;
  }
  var now = new Date();
  var y = now.getFullYear(), mo = null, day = null, h = 0, mi = 0, s = 0, pm = null;
  var hasDay = false, hasMonth = false, hasYear = false, p = 0;
  for (var i = 0; i < tokens.length; i++) {
    var t = tokens[i], part = parts[p];
    if (t === "tt" || t === "t") {
      if (part && /^[ap]/i.test(part)) { pm = /^p/i.test(part); p++; }
      continue;
    }
    if (part === undefined) return null;
    p++;
    var k = t.charAt(0);
    if (k === "m" && t.length >= 3 && !/^\d+$/.test(part)) {
      var key = part.toLowerCase().slice(0, 3);
      if (!__monthKeys.hasOwnProperty(key)) return null;
      mo = __monthKeys[key];
      hasMonth = true;
      continue;
    }
    if (!/^\d+$/.test(part)) return null;
    var n = Number(part);
    if (k === "y") {
      y = part.length <= 2 ? (n < 50 ? 2000 + n : 1900 + n) : n;
      hasYear = true;
    } else if (k === "m") { mo = n - 1; hasMonth = true; }
    else if (k === "d") { day = n; hasDay = true; }
    else if (k === "H" || k === "h") h = n;
    else if (k === "M") mi = n;
    else if (k === "s") s = n;
  }
  if (p < parts.length) return null;
  if (pm !== null) h = (h % 12) + (pm ? 12 : 0);
  if (mo === null) mo = hasDay || hasYear ? 0 : now.getMonth();
  if (day === null) day = hasMonth || hasYear ? 1 : now.getDate();
  var d = new Date(y, mo, day, h, mi, s);
  if (d.getFullYear() !== y || d.getMonth() !== mo || d.getDate() !== day || d.getHours() !== h || d.getMinutes() !== mi || s > 59) return null;
  return d;
}

function AFParseDateEx(text, format) { return __scand(format, text); }

function AFDate_FormatEx(cFormat) {
  if (event.value === "") return;
  var d = __scand(cFormat, event.value);
  event.value = d ? __printd(cFormat, d) : "";
}
function AFDate_KeystrokeEx(cFormat) {
  if (!event.willCommit || event.value === "") return;
  if (!__scand(cFormat, event.value)) {
    app.alert("Invalid date/time: please ensure that the date/time exists. Field [ " + event.target.name + " ] should match format " + cFormat);
    event.rc = false;
  }
}
function AFDate_Format(pdf) { AFDate_FormatEx(__dateFormats[pdf] || __dateFormats[0]); }
function AFDate_Keystroke(pdf) { AFDate_KeystrokeEx(__dateFormats[pdf] || __dateFormats[0]); }
function AFTime_FormatEx(cFormat) { AFDate_FormatEx(cFormat); }
function AFTime_KeystrokeEx(cFormat) { AFDate_KeystrokeEx(cFormat); }
function AFTime_Format(ptf) { AFDate_FormatEx(__timeFormats[ptf] || __timeFormats[0]); }
function AFTime_Keystroke(ptf) { AFDate_KeystrokeEx(__timeFormats[ptf] || __timeFormats[0]); }

// ---------- Special formats and masks ----------

/** psf: 0 zip code, 1 zip + 4, 2 phone number, 3 social security number. */
function AFSpecial_Format(psf) {
  var v = String(event.value);
  if (v === "") return;
  var d = v.replace(/\D/g, "");
  if (psf === 0) event.value = d.slice(0, 5);
  else if (psf === 1) event.value = d.slice(0, 5) + "-" + d.slice(5, 9);
  else if (psf === 2) event.value = d.length >= 10 ? "(" + d.slice(0, 3) + ") " + d.slice(3, 6) + "-" + d.slice(6, 10) : d.slice(0, 3) + "-" + d.slice(3, 7);
  else if (psf === 3) event.value = d.slice(0, 3) + "-" + d.slice(3, 5) + "-" + d.slice(5, 9);
}
function AFSpecial_Keystroke(psf) {
  if (!event.willCommit || event.value === "") return;
  var n = String(event.value).replace(/\D/g, "").length;
  var ok = psf === 0 ? n === 5 : psf === 1 ? n === 9 : psf === 2 ? n === 7 || n === 10 : n === 9;
  if (!ok) {
    app.alert("The value entered does not match the format of the field [ " + event.target.name + " ]");
    event.rc = false;
  }
}
/** Mask: 9 a digit, A a letter, O a letter or digit, X anything; other
 * characters stand for themselves. */
function AFSpecial_KeystrokeEx(mask) {
  if (!event.willCommit || event.value === "") return;
  var v = String(event.value), ok = v.length === mask.length;
  for (var i = 0; ok && i < mask.length; i++) {
    var m = mask.charAt(i), c = v.charAt(i);
    if (m === "9") ok = /\d/.test(c);
    else if (m === "A") ok = /[A-Za-z\u00C0-\u024F]/.test(c);
    else if (m === "O") ok = /[A-Za-z0-9\u00C0-\u024F]/.test(c);
    else if (m !== "X") ok = c === m;
  }
  if (!ok) {
    app.alert("The value entered does not match the format of the field [ " + event.target.name + " ] ( " + mask + " )");
    event.rc = false;
  }
}

var util = {
  printd: function (format, d) { return __printd(format, d); },
  scand: function (format, text) { return __scand(format, text); },
  printx: function (format, text) { return String(text); },
  printf: function (format) {
    var args = arguments, at = 1;
    return String(format).replace(/%(,[0-3])?([+ 0#]*)(\d+)?(\.\d+)?([dfsx%])/g, function (all, sep, flags, width, prec, kind) {
      if (kind === "%") return "%";
      var v = args[at++], out;
      if (kind === "s") out = String(v);
      else if (kind === "x") out = Math.trunc(Number(v)).toString(16).toUpperCase();
      else {
        var n = Number(v), dec = kind === "d" ? 0 : prec ? Number(prec.slice(1)) : 6;
        var style = sep ? Number(sep.charAt(1)) : 1;
        out = (n < 0 ? "-" : flags.indexOf("+") >= 0 ? "+" : "") + __number(kind === "d" ? Math.trunc(n) : n, dec, style);
      }
      while (width && out.length < Number(width)) out = (flags.indexOf("0") >= 0 ? "0" : " ") + out;
      return out;
    });
  }
};

// ---------- Running the scripts of a form ----------

function __run(name, script, ev) {
  event = ev;
  event.target = new __Field(name);
  event.targetName = name;
  if (event.rc === undefined) event.rc = true;
  try {
    Function(script).call(__doc);
  } catch (e) {
    __log.push(name + ": " + e);
    return false;
  }
  return true;
}

/** One committed change of a form, as Acrobat runs it: the changed field's
 * keystroke and validate scripts (either may refuse the value), then every
 * calculation in the form's order, then the format of every field whose
 * value is shown anew.
 *
 * input: { fields: { name: {...} }, order: [names], changed: name | null, value: string }
 * result: { rejected: bool, message, values: { name: value }, display: { name: text }, props, alerts, log } */
function __commit(json) {
  var input = JSON.parse(json);
  __fields = input.fields;
  __changed = {};
  __props = {};
  __alerts = [];
  __log = [];
  var result = { rejected: false, message: "", values: {}, display: {}, props: __props, alerts: __alerts, log: __log };
  var name = input.changed;
  if (name !== null && __fields.hasOwnProperty(name)) {
    var f = __fields[name], s = f.scripts || {}, value = String(input.value);
    var steps = [s.keystroke, s.validate];
    for (var i = 0; i < steps.length; i++) {
      if (!steps[i]) continue;
      var ev = { value: value, willCommit: true, rc: true, change: "", name: i === 0 ? "Keystroke" : "Validate", type: "Field" };
      if (__run(name, steps[i], ev) && event.rc === false) {
        result.rejected = true;
        result.message = __alerts.join("\n");
        return JSON.stringify(result);
      }
      if (event.value !== undefined && event.value !== null) value = String(event.value);
    }
    f.value = value;
    __changed[name] = true;
  }
  return JSON.stringify(__finish(input, name, result));
}

/** A click on a field (a button's script), then the calculations and
 * formats its changes set off.
 *
 * input: { fields, order, changed: the field's name, value: the script } */
function __action(json) {
  var input = JSON.parse(json);
  __fields = input.fields;
  __changed = {};
  __props = {};
  __alerts = [];
  __log = [];
  var result = { rejected: false, message: "", values: {}, display: {}, props: __props, alerts: __alerts, log: __log };
  __run(input.changed, input.value, { value: "", rc: true, name: "Mouse Up", type: "Field" });
  return JSON.stringify(__finish(input, input.changed, result));
}

function __finish(input, name, result) {
  for (var c = 0; c < input.order.length; c++) {
    var target = input.order[c], tf = __fields[target];
    if (!tf || !tf.scripts || !tf.scripts.calculate) continue;
    var cev = { value: tf.value, rc: true, name: "Calculate", type: "Field", source: name ? new __Field(name) : null };
    if (!__run(target, tf.scripts.calculate, cev) || event.rc === false) continue;
    var v = event.value;
    var text = v === null || v === undefined ? "" : typeof v === "number" ? String(__round(v)) : String(v);
    if (text !== tf.value) {
      tf.value = text;
      __changed[target] = true;
    }
  }
  for (var n in __fields) {
    var fl = __fields[n];
    if (__changed[n]) result.values[n] = fl.value;
    if (fl.scripts && fl.scripts.format && (name === null || __changed[n])) {
      var fev = { value: fl.value, rc: true, willCommit: true, name: "Format", type: "Field" };
      if (__run(n, fl.scripts.format, fev)) result.display[n] = event.value === null || event.value === undefined ? "" : String(event.value);
    }
  }
  return result;
}
