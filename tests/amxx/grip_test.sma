/*
 * gRIP plugin-side tests. Run by tests/amxx/run.sh on a stock HLDS.
 *
 * Map 1 runs the JSON and HTTP checks, starts one slow request and changes
 * the map. Map 2 checks that the slow request's handler never ran (requests
 * are dropped at map change), makes one more request, prints
 *   GRIP_TEST_RESULT pass=<n> fail=<n>
 * and quits.
 */

#include <amxmodx>
#include <grip>

#define BASE "http://127.0.0.1:18080"

new g_pass, g_fail;
new g_pending;
new g_errors;
new GripRequestCancellation:g_self_check;
new GripRequestCancellation:g_cancelled;

url(const path[])
{
	static buffer[64];
	formatex(buffer, charsmax(buffer), "%s%s", BASE, path);
	return buffer;
}

check(ok, const what[])
{
	if (ok) {
		g_pass++;
	} else {
		g_fail++;
		server_print("GRIP_TEST FAIL: %s", what);
	}
}

public plugin_init()
{
	register_plugin("gRIP tests", "1.0.0", "gRIP");
	set_error_filter("on_native_error");

	new phase[4];
	get_localinfo("grip_test_phase", phase, charsmax(phase));
	if (phase[0] == EOS) {
		set_localinfo("grip_test_phase", "2");
		set_task(1.0, "phase1");
	} else {
		set_task(1.0, "phase2");
	}
}

// Native errors are expected in the error tests. The filter itself calls
// gRIP natives: the module must not be busy while it logs an error.
public on_native_error(error, bool:debugging, message[])
{
	g_errors++;
	new GripJSONValue:v = grip_json_init_null();
	grip_destroy_json_value(v);
	server_print("GRIP_TEST expected native error: %s", message);
	return PLUGIN_HANDLED;
}

// ------------------------------------------------------------------ map 1

public phase1()
{
	json_tests();

	// Each error test runs in its own task: a native error stops the
	// function that called the native.
	set_task(0.1, "err_array_remove");
	set_task(0.2, "err_cycle");
	set_task(0.3, "err_has_value_type");
	set_task(0.4, "err_bad_uri");
	set_task(0.5, "err_check");

	http_tests();
	set_task(0.5, "wait_for_http", .flags = "b");
}

json_tests()
{
	new err[128], buf[256];

	// Upstream #155: a missing key is just "no", not an error.
	new GripJSONValue:empty = grip_json_parse_string("{  }", err, charsmax(err));
	check(empty != Invalid_GripJSONValue, "parse {  }");
	check(!grip_json_object_has_value(empty, "someKey"), "has_value on a missing key is false");

	// grip_json_deep_copy was declared in grip.inc but never registered.
	new GripJSONValue:copy = grip_json_deep_copy(empty);
	check(copy != Invalid_GripJSONValue && grip_json_equals(copy, empty), "deep_copy");

	// Dot notation: set creates objects, remove understands it.
	grip_json_object_set_number(copy, "a.b", 3, true);
	check(grip_json_object_get_number(copy, "a.b", true) == 3, "dot notation set/get");
	check(grip_json_object_remove(copy, "a.b", true), "dot notation remove");
	check(!grip_json_object_has_value(copy, "a.b", .dot_not = true), "removed key is gone");

	// Floats.
	new GripJSONValue:f = grip_json_init_float(1.5);
	check(grip_json_get_float(f) == 1.5, "float round trip");
	grip_json_serial_to_string(f, buf, charsmax(buf));
	check(equal(buf, "1.5"), "float serializes as 1.5");

	new GripJSONValue:arr = grip_json_parse_string("[0.25, 7, true, ^"x^"]", err, charsmax(err));
	check(grip_json_array_get_float(arr, 0) == 0.25, "array_get_float");
	check(grip_json_array_get_number(arr, 1) == 7, "array_get_number");
	check(grip_json_array_get_bool(arr, 2), "array_get_bool");

	// String copies return the bytes written.
	new small[4];
	check(grip_json_array_get_string(arr, 3, small, charsmax(small)) == 1, "get_string returns bytes written");
	check(grip_json_serial_to_string(arr, small, charsmax(small)) == 3, "truncated copy returns bytes written");

	// validate() follows its documentation.
	new GripJSONValue:schema = grip_json_parse_string("{^"name^":^"^",^"age^":0}", err, charsmax(err));
	new GripJSONValue:joe = grip_json_parse_string("{^"name^":^"Joe^",^"age^":25,^"x^":1}", err, charsmax(err));
	new GripJSONValue:cucumber = grip_json_parse_string("{^"name^":^"Joe^",^"age^":^"Cucumber^"}", err, charsmax(err));
	check(grip_json_validate(schema, joe), "validate accepts extra keys");
	check(!grip_json_validate(schema, cucumber), "validate checks types");

	// Parse errors go to the buffer, not the error log.
	new before = g_errors;
	check(grip_json_parse_string("{oops", err, charsmax(err)) == Invalid_GripJSONValue && err[0] != EOS, "parse error text");
	check(grip_json_parse_file("does/not/exist.json", err, charsmax(err)) == Invalid_GripJSONValue, "missing file");
	check(g_errors == before, "parse failures are not native errors");

	// Reference semantics: a member handle shares its node with the parent.
	new GripJSONValue:root = grip_json_parse_string("{^"inner^":{}}", err, charsmax(err));
	new GripJSONValue:inner = grip_json_object_get_value(root, "inner");
	grip_json_object_set_string(inner, "k", "v");
	grip_json_serial_to_string(root, buf, charsmax(buf));
	check(equal(buf, "{^"inner^":{^"k^":^"v^"}}"), "member handles share nodes");

	grip_destroy_json_value(empty);
	grip_destroy_json_value(copy);
	grip_destroy_json_value(f);
	grip_destroy_json_value(arr);
	grip_destroy_json_value(schema);
	grip_destroy_json_value(joe);
	grip_destroy_json_value(cucumber);
	grip_destroy_json_value(root);
	grip_destroy_json_value(inner);
}

public err_array_remove()
{
	new GripJSONValue:arr = grip_json_init_array();
	grip_json_array_remove(arr, 5); // native error; used to abort the server
}

public err_cycle()
{
	new GripJSONValue:obj = grip_json_init_object();
	grip_json_object_set_value(obj, "self", obj); // native error
}

public err_has_value_type()
{
	new GripJSONValue:obj = grip_json_init_object();
	grip_json_object_has_value(obj, "x", GripJSONType:42); // native error
}

public err_bad_uri()
{
	grip_request("not a uri", Empty_GripBody, GripRequestTypeGet, "h_never"); // native error
}

public err_check()
{
	check(g_errors == 4, "each error test raised exactly one native error");
}

http_tests()
{
	g_pending++;
	grip_request(url("/hello"), Empty_GripBody, GripRequestTypeGet, "h_get", .userData = 11);

	// POST a JSON body (with a UTF-8 name) and a header.
	new GripJSONValue:obj = grip_json_init_object();
	grip_json_object_set_string(obj, "name", "Jöe");
	new GripBody:body = grip_body_from_json(obj);
	new GripRequestOptions:opts = grip_create_default_options(5.0);
	grip_options_add_header(opts, "X-Test", "yes");
	g_pending++;
	grip_request(url("/echo"), body, GripRequestTypePost, "h_post", opts);
	grip_destroy_body(body);
	grip_destroy_options(opts);
	grip_destroy_json_value(obj);

	g_pending++;
	grip_request(url("/missing"), Empty_GripBody, GripRequestTypeGet, "h_missing");

	new GripRequestOptions:short = grip_create_default_options(0.3);
	g_pending++;
	grip_request(url("/slow"), Empty_GripBody, GripRequestTypeGet, "h_timeout", short);
	grip_destroy_options(short);

	g_pending++;
	g_cancelled = grip_request(url("/slow"), Empty_GripBody, GripRequestTypeGet, "h_cancelled");
	check(grip_cancel_request(g_cancelled) == 1, "cancel");
	check(!grip_is_request_active(g_cancelled), "cancelled request is not active");

	g_pending++;
	grip_request("http://127.0.0.1:9/", Empty_GripBody, GripRequestTypeGet, "h_refused");

	// Upstream #243: a burst of requests, as when a full server changes map.
	for (new i = 0; i < 40; i++) {
		g_pending++;
		grip_request(url("/hello"), Empty_GripBody, GripRequestTypeGet, "h_burst", .userData = i);
	}

	file_tests();

	new net[4];
	get_localinfo("grip_test_net", net, charsmax(net));
	if (net[0] == '1') {
		// Real DNS through the host's resolv.conf (trust-ad and all) and TLS.
		g_pending++;
		grip_request("https://example.com/", Empty_GripBody, GripRequestTypeGet, "h_internet");
	}
}


// Files and background JSON (#124, #125). Paths are relative to the game
// directory, so these also check the C++ glue's path handling.
file_tests()
{
	new fp = fopen("addons/amxmodx/data/grip_upload.txt", "wt");
	fputs(fp, "file body");
	fclose(fp);
	new GripBody:body = grip_body_from_file("addons/amxmodx/data/grip_upload.txt");
	check(body != Invalid_GripBody, "body from file");
	g_pending++;
	grip_request(url("/echo"), body, GripRequestTypePost, "h_upload");
	grip_destroy_body(body);

	// Forms (#185).
	new GripBody:form = grip_body_create_form();
	grip_body_form_add_field(form, "email", "test@test.com");
	grip_body_form_add_field(form, "note", "a b");
	g_pending++;
	grip_request(url("/echo"), form, GripRequestTypePost, "h_form");
	grip_destroy_body(form);

	form = grip_body_create_form(.multipart = true);
	grip_body_form_add_field(form, "email", "test@test.com");
	check(grip_body_form_add_file(form, "upload", "addons/amxmodx/data/grip_upload.txt") == 1, "form file");
	g_pending++;
	grip_request(url("/echo"), form, GripRequestTypePost, "h_multipart");
	grip_destroy_body(form);

	delete_file("addons/amxmodx/data/grip_download.txt");
	g_pending++;
	grip_request_to_file(url("/hello"), Empty_GripBody, GripRequestTypeGet, "addons/amxmodx/data/grip_download.txt", "h_download");

	new GripRequestOptions:opts = grip_create_default_options(5.0);
	grip_options_parse_json(opts);
	g_pending++;
	grip_request(url("/echo"), Empty_GripBody, GripRequestTypeGet, "h_parsed", opts);
	grip_destroy_options(opts);

	fp = fopen("addons/amxmodx/data/grip_data.json", "wt");
	fputs(fp, "{^"n^":7}");
	fclose(fp);
	g_pending++;
	grip_json_parse_file_async("addons/amxmodx/data/grip_data.json", "h_parse_file", .userData = 3);
}

public h_upload()
{
	g_pending--;
	new err[128], value[64];
	new GripJSONValue:echo = grip_json_parse_response_body(err, charsmax(err));
	grip_json_object_get_string(echo, "body", value, charsmax(value));
	check(equal(value, "file body"), "file body was uploaded");
	grip_destroy_json_value(echo);
}

public h_form()
{
	g_pending--;
	new err[128], value[128];
	new GripJSONValue:echo = grip_json_parse_response_body(err, charsmax(err));
	grip_json_object_get_string(echo, "content-type", value, charsmax(value));
	check(equal(value, "application/x-www-form-urlencoded"), "form content type");
	grip_json_object_get_string(echo, "body", value, charsmax(value));
	check(equal(value, "email=test%40test.com&note=a+b"), "form body");
	grip_destroy_json_value(echo);
}

public h_multipart()
{
	g_pending--;
	new err[128], value[512];
	new GripJSONValue:echo = grip_json_parse_response_body(err, charsmax(err));
	grip_json_object_get_string(echo, "content-type", value, charsmax(value));
	check(equal(value, "multipart/form-data; boundary=", 30), "multipart content type");
	grip_json_object_get_string(echo, "body", value, charsmax(value));
	check(contain(value, "filename=^"grip_upload.txt^"") != -1 && contain(value, "file body") != -1, "multipart file part");
	check(contain(value, "test@test.com") != -1, "multipart field");
	grip_destroy_json_value(echo);
}

public h_download()
{
	g_pending--;
	new body[16], line[16], len;
	check(grip_get_response_status_code() == 200, "download status 200");
	check(grip_get_response_body_string(body, charsmax(body)) == 0, "a saved body is not kept in memory");
	read_file("addons/amxmodx/data/grip_download.txt", 0, line, charsmax(line), len);
	check(equal(line, "hello"), "download saved to the file");
}

public h_parsed()
{
	g_pending--;
	new err[128], value[16];
	new GripJSONValue:echo = grip_json_parse_response_body(err, charsmax(err));
	check(echo != Invalid_GripJSONValue, "body parsed in the background");
	grip_json_object_get_string(echo, "method", value, charsmax(value));
	check(equal(value, "GET"), "background-parsed value");
	grip_destroy_json_value(echo);
}

public h_parse_file(const userData)
{
	g_pending--;
	new err[128];
	check(grip_get_response_state() == GripResponseStateSuccessful, "file parse succeeded");
	new GripJSONValue:data = grip_json_parse_response_body(err, charsmax(err));
	check(data != Invalid_GripJSONValue && grip_json_object_get_number(data, "n") == 7, "file parsed in the background");
	check(userData == 3, "file parse user data");
	grip_destroy_json_value(data);
}

public h_get(const userData)
{
	g_pending--;
	new body[64];
	check(grip_get_response_state() == GripResponseStateSuccessful, "GET succeeded");
	check(grip_get_response_status_code() == 200, "GET status 200");
	check(grip_get_response_body_string(body, charsmax(body)) == 5 && equal(body, "hello"), "GET body");
	check(userData == 11, "user data is passed through");

	// Start a request from inside a handler and check it from the next one.
	g_pending++;
	g_self_check = grip_request(url("/hello"), Empty_GripBody, GripRequestTypeGet, "h_self");
	check(grip_is_request_active(g_self_check) == 1, "new request is active");
}

public h_self()
{
	g_pending--;
	check(!grip_is_request_active(g_self_check), "a request is not active inside its own handler");
}

public h_post()
{
	g_pending--;
	new err[128], value[64];
	new GripJSONValue:echo = grip_json_parse_response_body(err, charsmax(err));
	check(echo != Invalid_GripJSONValue, "POST response parses");
	grip_json_object_get_string(echo, "method", value, charsmax(value));
	check(equal(value, "POST"), "POST method");
	grip_json_object_get_string(echo, "body", value, charsmax(value));
	check(equal(value, "{^"name^":^"Jöe^"}"), "POST body");
	grip_json_object_get_string(echo, "x-test", value, charsmax(value));
	check(equal(value, "yes"), "custom header");
	grip_json_object_get_string(echo, "user-agent", value, charsmax(value));
	check(equal(value, "gRIP/", 5), "user agent");
	grip_destroy_json_value(echo);
}

public h_missing()
{
	g_pending--;
	check(grip_get_response_state() == GripResponseStateSuccessful, "404 is a response");
	check(grip_get_response_status_code() == 404, "status 404");
}

public h_timeout()
{
	g_pending--;
	new text[64];
	check(grip_get_response_state() == GripResponseStateTimeout, "timeout state");
	grip_get_error_description(text, charsmax(text));
	check(equal(text, "Request timed out"), "timeout description");
}

public h_cancelled()
{
	g_pending--;
	new text[64];
	check(grip_get_response_state() == GripResponseStateCancelled, "cancelled state");
	grip_get_error_description(text, charsmax(text));
	check(equal(text, "Request was cancelled"), "cancel description");
}

public h_refused()
{
	g_pending--;
	new text[256];
	check(grip_get_response_state() == GripResponseStateError, "connection refused is an error");
	check(grip_get_error_description(text, charsmax(text)) > 0, "error has a description");
	server_print("GRIP_TEST refused: %s", text);
}

new g_burst_ok;
public h_burst(const userData)
{
	g_pending--;
	new body[16];
	if (grip_get_response_state() == GripResponseStateSuccessful) {
		grip_get_response_body_string(body, charsmax(body));
		if (equal(body, "hello")) {
			g_burst_ok++;
		}
	}
}

public h_internet()
{
	g_pending--;
	new text[256];
	new GripResponseState:rstate = grip_get_response_state();
	if (rstate != GripResponseStateSuccessful) {
		grip_get_error_description(text, charsmax(text));
	}
	server_print("GRIP_TEST internet: rstate %d status %d %s", rstate,
		rstate == GripResponseStateSuccessful ? grip_get_response_status_code() : 0, text);
	check(rstate == GripResponseStateSuccessful, "HTTPS request to example.com");
}

public h_never()
{
	set_localinfo("grip_test_never", "ran");
}

new g_waited;
public wait_for_http()
{
	if (g_pending > 0 && ++g_waited < 40) {
		return;
	}
	remove_task();
	check(g_pending == 0, "every handler ran");
	check(g_burst_ok == 40, "all 40 burst requests succeeded");

	// A request still in flight at map change must be dropped quietly.
	grip_request(url("/slow"), Empty_GripBody, GripRequestTypeGet, "h_never");

	new totals[32];
	formatex(totals, charsmax(totals), "%d %d", g_pass, g_fail);
	set_localinfo("grip_test_totals", totals);
	server_print("GRIP_TEST map 1 done: pass=%d fail=%d, changing map", g_pass, g_fail);
	server_cmd("changelevel crossfire");
}

// ------------------------------------------------------------------ map 2

public phase2()
{
	new totals[32], pass[16], fail[16];
	get_localinfo("grip_test_totals", totals, charsmax(totals));
	parse(totals, pass, charsmax(pass), fail, charsmax(fail));
	g_pass = str_to_num(pass);
	g_fail = str_to_num(fail);

	g_pending++;
	grip_request(url("/hello"), Empty_GripBody, GripRequestTypeGet, "h_after_map_change");
	set_task(5.0, "finish");
}

public h_after_map_change()
{
	g_pending--;
	check(grip_get_response_state() == GripResponseStateSuccessful, "requests work after a map change");
}

public finish()
{
	new never[8];
	get_localinfo("grip_test_never", never, charsmax(never));
	check(never[0] == EOS, "handlers of requests dropped at map change never run");
	check(g_pending == 0, "map 2 handler ran");
	server_print("GRIP_TEST_RESULT pass=%d fail=%d", g_pass, g_fail);
	server_cmd("quit");
}
