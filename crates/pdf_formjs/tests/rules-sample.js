/* DOCURA-RULES 1 [{"targets":["firma","ustid"],"all":true,"conds":[{"field":"gewerblich","op":"checked","value":""}],"then":"show","value":"","clear":true},{"targets":["rabatt"],"all":false,"conds":[{"field":"summe","op":"gt","value":"100"},{"field":"kunde.art","op":"is","value":"Stamm *\/ \"x\""}],"then":"unlock","value":"","clear":false},{"targets":["hinweis"],"all":true,"conds":[{"field":"summe","op":"lt","value":"0,5"},{"field":"kunde.art","op":"notEmpty","value":""}],"then":"set","value":"Mindestmenge","clear":false},{"targets":["ustid"],"all":true,"conds":[{"field":"gewerblich","op":"checked","value":""},{"field":"land","op":"contains","value":"DE"}],"then":"require","value":"","clear":false}] */
(function (doc) {
  function v(name) { var f = doc.getField(name); return f ? String(f.valueAsString) : ""; }
  function n(name) { var s = v(name).replace(",", "."); return s === "" ? NaN : Number(s); }
  function on(name) { var s = v(name); return s !== "" && s !== "Off"; }
  function clear(f) { var s = f.type == "checkbox" || f.type == "radiobutton" ? "Off" : ""; if (String(f.valueAsString) != s) f.value = s; }
  function set(f, prop, x) { if (f[prop] !== x) f[prop] = x; }
  function each(names, fn) { for (var i = 0; i < names.length; i++) { var f = doc.getField(names[i]); if (f) fn(f); } }
  var r;
  r = (on("gewerblich"));
  each(["firma", "ustid"], function (f) { set(f, "display", r ? display.visible : display.hidden); if (!r) clear(f); });
  r = (n("summe") > 100) || (v("kunde.art") == "Stamm */ \"x\"");
  each(["rabatt"], function (f) { set(f, "readonly", !r); });
  r = (n("summe") < 0.5) && (v("kunde.art") != "");
  each(["hinweis"], function (f) { if (r && String(f.valueAsString) != "Mindestmenge") f.value = "Mindestmenge"; });
  r = (on("gewerblich")) && (v("land").indexOf("DE") >= 0);
  each(["ustid"], function (f) { set(f, "required", r); });
})(this);
