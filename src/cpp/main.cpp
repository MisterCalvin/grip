/*
 * gRIP
 * Copyright (c) 2018 Alik Aslanyan <cplusplus256@gmail.com>
 *
 *
 *	This program is free software; you can redistribute it and/or modify it
 *	under the terms of the GNU General Public License as published by the
 *	Free Software Foundation; either version 3 of the License, or (at
 *	your option) any later version.
 *
 *	This program is distributed in the hope that it will be useful, but
 *	WITHOUT ANY WARRANTY; without even the implied warranty of
 *	MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 *	General Public License for more details.
 *
 *	You should have received a copy of the GNU General Public License
 *	along with this program; if not, write to the Free Software Foundation,
 *	Inc., 59 Temple Place, Suite 330, Boston, MA  02111-1307  USA
 *
 *	In addition, as a special exception, the author gives permission to
 *	link the code of this program with the Half-Life Game Engine ("HL
 *	Engine") and Modified Game Libraries ("MODs") developed by Valve,
 *	L.L.C ("Valve").  You must obey the GNU General Public License in all
 *	respects for all of the code used other than the HL Engine and MODs
 *	from Valve.  If you modify this file, you may extend this exception
 *	to your version of the file, but you are not obligated to do so.  If
 *	you do not wish to do so, delete this exception statement from your
 *	version.
 *
 */


#include "fix_minmax.h"
#include "main.h"
#include "ffi.h"

#include "amxxmodule.h"
#include <vector>

#ifdef _WIN32
#include <string.h>
#define GRIP_STRCASECMP _stricmp
#else
#include <strings.h>
#define GRIP_STRCASECMP strcasecmp
#endif

#ifndef CI_PROJECT_URL
#define CI_PROJECT_URL ""
#endif

#ifndef CI_JOB_URL
#define CI_JOB_URL ""
#endif

#ifndef CI_PIPELINE_URL
#define CI_PIPELINE_URL ""
#endif

#ifndef CI_COMMIT_SHA
#define CI_COMMIT_SHA ""
#endif

#ifndef CI_COMMIT_SHORT_SHA
#define CI_COMMIT_SHORT_SHA ""
#endif

#ifndef CI_COMMIT_REF_NAME
#define CI_COMMIT_REF_NAME ""
#endif

#ifndef CI_RUNNER_DESCRIPTION
#define CI_RUNNER_DESCRIPTION ""
#endif


cell dummy;

#define ZERO_INIT_STACK_BUFFER(name, size) \
std::vector<char> name; \
name.resize(std::max(1, size + 1)); \
memset(&name[0], 0, std::max(1, size + 1) * sizeof(char))

#define MF_SetAmxStringSafe(amx, amx_cell, addr, size) MF_SetAmxString(amx, amx_cell, addr, std::max(0,size) * sizeof(char))
void log_error(const void* amx, const char* string) {
	MF_LogError((AMX*)amx, AMX_ERR_NATIVE, "%s", string);
}

void print_server_console(const char* string) {
	MF_PrintSrvConsole("%s", string);
}

void request_handler(cell forward_handle, cell user_data) {
	MF_ExecuteForward(
			forward_handle,
			user_data
	);
	MF_UnregisterSPForward(forward_handle);
}

//native GripBodyHandle:grip_body_from_string(str[]);
cell AMX_NATIVE_CALL grip_body_from_string_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_str };
	const char* str = MF_GetAmxString(amx, params[arg_str], 3, &dummy);
	return grip_body_from_string(amx, str);
}

//native grip_destroy_body(GripBodyHandle:body);
cell AMX_NATIVE_CALL grip_destroy_body_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_body };

	return grip_destroy_body(amx, params[arg_body]);
}

// native GripRequest:grip_request(const uri[], GripBodyHandle:body, GripRequestType:type, const handler[], GripRequestOptionsHandle:options = Invalid_GripRequestOptionsHandle, const userData);
// public RequestHandler(GripResponseHandle:handle, const userData);
cell AMX_NATIVE_CALL grip_request_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_uri, arg_body_handle, arg_type, arg_handler, arg_options, arg_user_data };


	const char* uri = MF_GetAmxString(amx, params[arg_uri], 2, &dummy);
	const char* handler_name = MF_GetAmxString(amx, params[arg_handler], 1, &dummy);
	cell handler_forward = MF_RegisterSPForwardByName(amx, handler_name, FP_CELL, FP_DONE);
	if (handler_forward < 1)
	{
		MF_LogError(amx, AMX_ERR_NATIVE, "Function not found: %s", handler_name);
		return 0;
	}

	cell request = grip_request(amx, handler_forward, uri, params[arg_body_handle], params[arg_type], request_handler, params[arg_options], params[arg_user_data]);
	if (request == 0)
	{
		// The request was rejected, so the handler will never run.
		MF_UnregisterSPForward(handler_forward);
	}

	return request;
}

// native GripRequestCancellation:grip_request_to_file(const uri[], GripBody:body, GripRequestType:type, const file[], const handler[], GripRequestOptions:options = Empty_GripRequestOptions, const any:userData = 0);
cell AMX_NATIVE_CALL grip_request_to_file_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_uri, arg_body_handle, arg_type, arg_file, arg_handler, arg_options, arg_user_data };

	const char* uri = MF_GetAmxString(amx, params[arg_uri], 2, &dummy);
	const char* handler_name = MF_GetAmxString(amx, params[arg_handler], 1, &dummy);
	// Relative to the game folder, like the other file natives.
	const char* file = MF_BuildPathname("%s", MF_GetAmxString(amx, params[arg_file], 0, &dummy));
	cell handler_forward = MF_RegisterSPForwardByName(amx, handler_name, FP_CELL, FP_DONE);
	if (handler_forward < 1)
	{
		MF_LogError(amx, AMX_ERR_NATIVE, "Function not found: %s", handler_name);
		return 0;
	}

	cell request = grip_request_to_file(amx, handler_forward, uri, params[arg_body_handle], params[arg_type], file, request_handler, params[arg_options], params[arg_user_data]);
	if (request == 0)
	{
		MF_UnregisterSPForward(handler_forward);
	}

	return request;
}

// native GripBody:grip_body_from_file(const file[]);
cell AMX_NATIVE_CALL grip_body_from_file_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_file };
	return grip_body_from_file(amx, MF_BuildPathname("%s", MF_GetAmxString(amx, params[arg_file], 0, &dummy)));
}

// native GripBody:grip_body_create_form(bool:multipart = false);
cell AMX_NATIVE_CALL grip_body_create_form_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_multipart };
	return grip_body_create_form(amx, params[arg_multipart] != 0);
}

// native grip_body_form_add_field(GripBody:body, const name[], const value[]);
cell AMX_NATIVE_CALL grip_body_form_add_field_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_body, arg_name, arg_value };
	return grip_body_form_add_field(amx, params[arg_body],
			MF_GetAmxString(amx, params[arg_name], 0, &dummy),
			MF_GetAmxString(amx, params[arg_value], 1, &dummy));
}

// native grip_body_form_add_file(GripBody:body, const name[], const file[], const filename[] = "", const content_type[] = "");
cell AMX_NATIVE_CALL grip_body_form_add_file_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_body, arg_name, arg_file, arg_filename, arg_content_type };
	const char* name = MF_GetAmxString(amx, params[arg_name], 1, &dummy);
	const char* filename = MF_GetAmxString(amx, params[arg_filename], 2, &dummy);
	const char* content_type = MF_GetAmxString(amx, params[arg_content_type], 3, &dummy);
	const char* file = MF_BuildPathname("%s", MF_GetAmxString(amx, params[arg_file], 0, &dummy));
	return grip_body_form_add_file(amx, params[arg_body], name, file, filename, content_type);
}

// native grip_options_parse_json(GripRequestOptions:options, bool:enable = true);
cell AMX_NATIVE_CALL grip_options_parse_json_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_options, arg_enable };
	return grip_options_parse_json(amx, params[arg_options], params[arg_enable] != 0);
}

// native GripRequestCancellation:grip_json_parse_file_async(const file[], const handler[], const any:userData = 0);
cell AMX_NATIVE_CALL grip_json_parse_file_async_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_file, arg_handler, arg_user_data };

	const char* handler_name = MF_GetAmxString(amx, params[arg_handler], 1, &dummy);
	const char* file = MF_BuildPathname("%s", MF_GetAmxString(amx, params[arg_file], 0, &dummy));
	cell handler_forward = MF_RegisterSPForwardByName(amx, handler_name, FP_CELL, FP_DONE);
	if (handler_forward < 1)
	{
		MF_LogError(amx, AMX_ERR_NATIVE, "Function not found: %s", handler_name);
		return 0;
	}

	cell request = grip_json_parse_file_async(amx, handler_forward, file, request_handler, params[arg_user_data]);
	if (request == 0)
	{
		MF_UnregisterSPForward(handler_forward);
	}

	return request;
}

cell AMX_NATIVE_CALL grip_cancel_request_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_cancellation };
	return grip_cancel_request(amx, params[arg_cancellation]);
}

cell AMX_NATIVE_CALL grip_get_response_state_amxx(AMX *amx, cell*) {
	return grip_get_response_state(amx);
}

cell AMX_NATIVE_CALL grip_get_response_status_code_amxx(AMX *amx, cell *) {
	return grip_get_response_status_code(amx);
}

cell AMX_NATIVE_CALL grip_is_request_active_amxx(AMX *, cell *params) {
	enum { arg_count, arg_request_id };
	return grip_is_request_active(params[arg_request_id]);
}

cell AMX_NATIVE_CALL grip_get_error_description_amxx(AMX *amx, cell *params) {
  enum { arg_count, arg_buffer, arg_buffer_size};

  ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);
  cell ret = grip_get_error_description(amx, &buffer[0], params[arg_buffer_size]);

  MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

  return ret;
}

cell AMX_NATIVE_CALL grip_get_response_body_string_amxx(AMX *amx, cell *params) {
  enum { arg_count, arg_buffer, arg_buffer_size};

  ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);
  cell ret = grip_get_response_body_string(amx, &buffer[0], params[arg_buffer_size]);

  MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

  return ret;
}

cell AMX_NATIVE_CALL grip_destroy_json_value_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_json_value};
	return grip_destroy_json_value(amx, params[arg_json_value]);
}

cell AMX_NATIVE_CALL grip_create_default_options_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_timeout};

	return grip_create_default_options(amx, amx_ctof(params[arg_timeout]));
}

cell AMX_NATIVE_CALL grip_destroy_options_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_options_handle};

	return grip_destroy_options(amx, params[arg_options_handle]);
}

cell AMX_NATIVE_CALL grip_options_add_header_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_options_handle, arg_header_name, arg_header_value};

	return grip_options_add_header(amx, params[arg_options_handle],
			MF_GetAmxString(amx, params[arg_header_name], 0, &dummy),
			MF_GetAmxString(amx, params[arg_header_value], 1, &dummy));
}

cell AMX_NATIVE_CALL grip_json_parse_response_body_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_buffer, arg_buffer_size, arg_is_comment};

	ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);

	cell ret = grip_json_parse_response_body(amx, &buffer[0], params[arg_buffer_size]);

	MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

	return ret;
}

cell AMX_NATIVE_CALL grip_json_parse_string_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_string, arg_buffer, arg_buffer_size, arg_is_comment};

	ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);

	cell ret = grip_json_parse_string(amx, MF_GetAmxString(amx, params[arg_string], 0, &dummy), &buffer[0], params[arg_buffer_size]);

	MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

	return ret;
}

cell AMX_NATIVE_CALL grip_json_parse_file_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_file, arg_buffer, arg_buffer_size, arg_is_comment};

	ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);

	cell ret = grip_json_parse_file(amx,
	        MF_BuildPathname("%s", MF_GetAmxString(amx, params[arg_file], 0, &dummy)),
	        &buffer[0], params[arg_buffer_size]);

	MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

	return ret;
}
cell AMX_NATIVE_CALL grip_json_equals_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value1, arg_value2 };
	return grip_json_equals(amx, params[arg_value1], params[arg_value2]);
}

cell AMX_NATIVE_CALL grip_json_get_type_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value };
	return grip_json_get_type(amx, params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_init_object_amxx(AMX *amx, cell *) {
	return grip_json_init_object(amx);
}

cell AMX_NATIVE_CALL grip_json_init_array_amxx(AMX *amx, cell *) {
	return grip_json_init_array(amx);
}

cell AMX_NATIVE_CALL grip_json_init_string_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_string };
	return grip_json_init_string(amx, MF_GetAmxString(amx, params[arg_string], 2, &dummy));
}

cell AMX_NATIVE_CALL grip_json_init_number_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value };
	return grip_json_init_number(amx, params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_init_float_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value };
	return grip_json_init_float(amx, amx_ctof(params[arg_value]));
}

cell AMX_NATIVE_CALL grip_json_init_bool_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value };
	return grip_json_init_bool(amx, params[arg_value] != 0);
}

cell AMX_NATIVE_CALL grip_json_init_null_amxx(AMX *amx, cell *) {
	return grip_json_init_null(amx);
}

cell AMX_NATIVE_CALL grip_json_get_string_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value, arg_buffer, arg_buffer_size};

	ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);

	cell ret = grip_json_get_string(amx, params[arg_value], &buffer[0], params[arg_buffer_size]);

	MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

	return ret;
}

cell AMX_NATIVE_CALL grip_json_get_number_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value};
	return grip_json_get_number(amx, params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_get_float_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value};

	// Returns the float's bit pattern, i.e. amx_ftoc() of the value.
	return grip_json_get_float(amx, params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_get_bool_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_value};

	return grip_json_get_bool(amx, params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_array_get_value_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_array, arg_index};

	return grip_json_array_get_value(amx, params[arg_array], params[arg_index]);
}

cell AMX_NATIVE_CALL grip_json_array_get_string_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_array, arg_index, arg_buffer, arg_buffer_size};

	ZERO_INIT_STACK_BUFFER(buffer, params[arg_buffer_size]);

	cell ret = grip_json_array_get_string(amx, params[arg_array], params[arg_index], &buffer[0], params[arg_buffer_size]);

	MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_buffer_size]);

	return ret;
}

cell AMX_NATIVE_CALL grip_json_array_get_number_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_array, arg_index};

	return grip_json_array_get_number(amx, params[arg_array], params[arg_index]);
}

cell AMX_NATIVE_CALL grip_json_array_get_float_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_array, arg_index};

	// Returns the float's bit pattern, i.e. amx_ftoc() of the value.
	return grip_json_array_get_float(amx, params[arg_array], params[arg_index]);
}


cell AMX_NATIVE_CALL grip_json_array_get_bool_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_array, arg_index};

	return grip_json_array_get_bool(amx, params[arg_array], params[arg_index]);
}

cell AMX_NATIVE_CALL grip_json_array_get_count_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_array};

	return grip_json_array_get_count(amx, params[arg_array]);
}

cell AMX_NATIVE_CALL grip_json_array_replace_value_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index, arg_value};

	return grip_json_array_replace_value(amx, params[arg_array], params[arg_index], params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_array_replace_string_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index, arg_string};

	const char* string = MF_GetAmxString(amx, params[arg_string], 3, &dummy);
	return grip_json_array_replace_string(amx, params[arg_array], params[arg_index], string);
}

cell AMX_NATIVE_CALL grip_json_array_replace_number_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index, arg_value};

	return grip_json_array_replace_number(amx, params[arg_array], params[arg_index], params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_array_replace_float_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index, arg_value};

	return grip_json_array_replace_float(amx, params[arg_array], params[arg_index], amx_ctof(params[arg_value]));
}

cell AMX_NATIVE_CALL grip_json_array_replace_bool_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index, arg_value};

	return grip_json_array_replace_bool(amx, params[arg_array], params[arg_index], params[arg_value] != 0);
}

cell AMX_NATIVE_CALL grip_json_array_replace_null_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index};

	return grip_json_array_replace_null(amx, params[arg_array], params[arg_index]);
}

cell AMX_NATIVE_CALL grip_json_array_append_value_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_value};

	return grip_json_array_append_value(amx, params[arg_array], params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_array_append_string_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_string};

	const char* string = MF_GetAmxString(amx, params[arg_string], 3, &dummy);
	return grip_json_array_append_string(amx, params[arg_array], string);
}

cell AMX_NATIVE_CALL grip_json_array_append_number_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_value};

	return grip_json_array_append_number(amx, params[arg_array], params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_array_append_float_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_value};

	return grip_json_array_append_float(amx, params[arg_array], amx_ctof(params[arg_value]));
}

cell AMX_NATIVE_CALL grip_json_array_append_bool_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_value};

	return grip_json_array_append_bool(amx, params[arg_array], params[arg_value] != 0);
}

cell AMX_NATIVE_CALL grip_json_array_append_null_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array};

	return grip_json_array_append_null(amx, params[arg_array]);
}


cell AMX_NATIVE_CALL grip_json_array_remove_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array, arg_index};

	return grip_json_array_remove(amx, params[arg_array], params[arg_index]);
}

cell AMX_NATIVE_CALL grip_json_array_clear_amxx(AMX *amx, cell *params) {
	enum {arg_count, arg_array};

	return grip_json_array_clear(amx, params[arg_array]);
}

cell AMX_NATIVE_CALL grip_json_object_get_value_amxx(AMX *amx, cell *params) {
    enum {arg_count, arg_object, arg_name, arg_dot_notation};

    const char* name = MF_GetAmxString(amx, params[arg_name], 3, &dummy);

    return grip_json_object_get_value(amx, params[arg_object], name, params[arg_dot_notation] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_get_string_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_buffer, arg_maxlen, arg_dotnot };

    ZERO_INIT_STACK_BUFFER(buffer, params[arg_maxlen]);

    cell ret = grip_json_object_get_string(amx, params[arg_object],
                                       MF_GetAmxString(amx, params[arg_name], 1, &dummy),
                                       &buffer[0], params[arg_maxlen], params[arg_dotnot] != 0);

    MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_maxlen]);

    return ret;
}

cell AMX_NATIVE_CALL grip_json_object_get_number_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_object, arg_name, arg_dotnot };

	return grip_json_object_get_number(amx, params[arg_object],
			MF_GetAmxString(amx, params[arg_name], 1, &dummy),
			params[arg_dotnot] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_get_float_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_object, arg_name, arg_dotnot };

	// Returns the float's bit pattern, i.e. amx_ftoc() of the value.
	return grip_json_object_get_float(amx, params[arg_object],
									   MF_GetAmxString(amx, params[arg_name], 1, &dummy),
									   params[arg_dotnot] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_get_bool_amxx(AMX *amx, cell *params) {
	enum { arg_count, arg_object, arg_name, arg_dotnot };

	return grip_json_object_get_bool(amx, params[arg_object],
									   MF_GetAmxString(amx, params[arg_name], 1, &dummy),
									   params[arg_dotnot] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_get_count_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object };

    return grip_json_object_get_count(amx, params[arg_object]);
}

cell AMX_NATIVE_CALL grip_json_object_get_name_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_index, arg_buffer, arg_maxlen };

    ZERO_INIT_STACK_BUFFER(buffer, params[arg_maxlen]);

    cell ret = grip_json_object_get_name(amx, params[arg_object], params[arg_index],
                                     &buffer[0],
                                     params[arg_maxlen]);

    MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_maxlen]);

    return ret;
}

cell AMX_NATIVE_CALL grip_json_object_get_value_at_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_index };

    return grip_json_object_get_value_at(amx, params[arg_object], params[arg_index]);
}

cell AMX_NATIVE_CALL grip_json_object_has_value_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_type, arg_dot_not };

    return grip_json_object_has_value(amx, params[arg_object],
            MF_GetAmxString(amx, params[arg_name], 3, &dummy),
            params[arg_type], params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_set_value_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_value, arg_dot_not };

    return grip_json_object_set_value(amx, params[arg_object],
                                      MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                      params[arg_value], params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_set_string_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_string, arg_dot_not };


    return grip_json_object_set_string(amx, params[arg_object],
                                       MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                       MF_GetAmxString(amx, params[arg_string], 2, &dummy),
                                       params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_set_number_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_number, arg_dot_not };


    return grip_json_object_set_number(amx, params[arg_object],
                                       MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                       params[arg_number],
                                       params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_set_float_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_number, arg_dot_not };


    return grip_json_object_set_float(amx, params[arg_object],
                                       MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                       amx_ctof(params[arg_number]),
                                       params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_set_bool_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_value, arg_dot_not };


    return grip_json_object_set_bool(amx, params[arg_object],
                                      MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                      params[arg_value] != 0,
                                      params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_set_null_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_dot_not };

    return grip_json_object_set_null(amx, params[arg_object],
                                     MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                     params[arg_dot_not] != 0);
}


cell AMX_NATIVE_CALL grip_json_object_remove_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object, arg_name, arg_dot_not };

    return grip_json_object_remove(amx, params[arg_object],
                                     MF_GetAmxString(amx, params[arg_name], 3, &dummy),
                                     params[arg_dot_not] != 0);
}

cell AMX_NATIVE_CALL grip_json_object_clear_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_object };

    return grip_json_object_clear(amx, params[arg_object]);
}

cell AMX_NATIVE_CALL grip_json_serial_size_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_value, arg_pretty, arg_null_byte, arg_recursion_limit };
    return grip_json_serial_size(amx, params[arg_value], params[arg_pretty] != 0, params[arg_null_byte] != 0, params[arg_recursion_limit]);
}

cell AMX_NATIVE_CALL grip_json_serial_to_string_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_value, arg_buffer, arg_maxlen, arg_pretty, arg_recursion_limit };
    ZERO_INIT_STACK_BUFFER(buffer, params[arg_maxlen]);
    cell ret = grip_json_serial_to_string(amx, params[arg_value], params[arg_pretty] != 0, &buffer[0], params[arg_maxlen], params[arg_recursion_limit]);
    MF_SetAmxStringSafe(amx, params[arg_buffer], &buffer[0], params[arg_maxlen]);
    return ret;
}

cell AMX_NATIVE_CALL grip_json_serial_to_file_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_value, arg_file, arg_pretty, arg_recursion_limit };
    return grip_json_serial_to_file(amx, params[arg_value], 
            MF_BuildPathname("%s", MF_GetAmxString(amx, params[arg_file], 3, &dummy)),
            params[arg_pretty] != 0,
            params[arg_recursion_limit]);
}


cell AMX_NATIVE_CALL grip_json_deep_copy_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_value };
    return grip_json_deep_copy(amx, params[arg_value]);
}

cell AMX_NATIVE_CALL grip_json_validate_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_schema, arg_value};
    return grip_json_validate(amx, params[arg_schema], params[arg_value]);
}

cell AMX_NATIVE_CALL grip_body_from_json_amxx(AMX *amx, cell *params) {
    enum { arg_count, arg_value, arg_pretty, arg_recursion_limit};
    return grip_body_from_json(amx, params[arg_value], params[arg_pretty] != 0, params[arg_recursion_limit]);
}

AMX_NATIVE_INFO grip_exports[] = {
	{"grip_request", grip_request_amxx},
	{"grip_request_to_file", grip_request_to_file_amxx},
	{"grip_body_from_file", grip_body_from_file_amxx},
	{"grip_body_create_form", grip_body_create_form_amxx},
	{"grip_body_form_add_field", grip_body_form_add_field_amxx},
	{"grip_body_form_add_file", grip_body_form_add_file_amxx},
	{"grip_options_parse_json", grip_options_parse_json_amxx},
	{"grip_json_parse_file_async", grip_json_parse_file_async_amxx},
	{"grip_destroy_body", grip_destroy_body_amxx},
	{"grip_body_from_string", grip_body_from_string_amxx},
	{"grip_cancel_request", grip_cancel_request_amxx},
	{"grip_get_response_state", grip_get_response_state_amxx},
	{"grip_is_request_active", grip_is_request_active_amxx},
	{"grip_get_error_description", grip_get_error_description_amxx},
	{"grip_get_response_body_string", grip_get_response_body_string_amxx},
	{"grip_json_parse_response_body", grip_json_parse_response_body_amxx},
	{"grip_destroy_json_value", grip_destroy_json_value_amxx},
	{"grip_create_default_options", grip_create_default_options_amxx},
	{"grip_destroy_options", grip_destroy_options_amxx},
	{"grip_options_add_header", grip_options_add_header_amxx},
	{"grip_get_response_status_code", grip_get_response_status_code_amxx},
	{"grip_json_parse_string", grip_json_parse_string_amxx},
	{"grip_json_parse_file", grip_json_parse_file_amxx},
	{"grip_json_equals", grip_json_equals_amxx},
	{"grip_json_get_type", grip_json_get_type_amxx},
	{"grip_json_init_object", grip_json_init_object_amxx},
	{"grip_json_init_array", grip_json_init_array_amxx},
	{"grip_json_init_string", grip_json_init_string_amxx},
	{"grip_json_init_number", grip_json_init_number_amxx},
	{"grip_json_init_float", grip_json_init_float_amxx},
	{"grip_json_init_bool", grip_json_init_bool_amxx},
	{"grip_json_init_null", grip_json_init_null_amxx},
	{"grip_json_deep_copy", grip_json_deep_copy_amxx},
	{"grip_json_get_string", grip_json_get_string_amxx},
	{"grip_json_get_number", grip_json_get_number_amxx},
	{"grip_json_get_float", grip_json_get_float_amxx},
	{"grip_json_get_bool", grip_json_get_bool_amxx},
	{"grip_json_array_get_value", grip_json_array_get_value_amxx},
	{"grip_json_array_get_string", grip_json_array_get_string_amxx},
	{"grip_json_array_get_number", grip_json_array_get_number_amxx},
	{"grip_json_array_get_float", grip_json_array_get_float_amxx},
	{"grip_json_array_get_bool", grip_json_array_get_bool_amxx},
	{"grip_json_array_get_count", grip_json_array_get_count_amxx},
	{"grip_json_array_replace_value", grip_json_array_replace_value_amxx},
	{"grip_json_array_replace_string", grip_json_array_replace_string_amxx},
	{"grip_json_array_replace_number", grip_json_array_replace_number_amxx},
	{"grip_json_array_replace_float", grip_json_array_replace_float_amxx},
	{"grip_json_array_replace_bool", grip_json_array_replace_bool_amxx},
	{"grip_json_array_replace_null", grip_json_array_replace_null_amxx},
	{"grip_json_array_append_value", grip_json_array_append_value_amxx},
	{"grip_json_array_append_string", grip_json_array_append_string_amxx},
	{"grip_json_array_append_number", grip_json_array_append_number_amxx},
	{"grip_json_array_append_float", grip_json_array_append_float_amxx},
	{"grip_json_array_append_bool", grip_json_array_append_bool_amxx},
	{"grip_json_array_append_null", grip_json_array_append_null_amxx},
	{"grip_json_array_remove", grip_json_array_remove_amxx},
	{"grip_json_array_clear", grip_json_array_clear_amxx},
    {"grip_json_object_get_value", grip_json_object_get_value_amxx},
    {"grip_json_object_get_string", grip_json_object_get_string_amxx},
	{"grip_json_object_get_number", grip_json_object_get_number_amxx},
	{"grip_json_object_get_float", grip_json_object_get_float_amxx},
	{"grip_json_object_get_bool", grip_json_object_get_bool_amxx},
    {"grip_json_object_get_count", grip_json_object_get_count_amxx},
    {"grip_json_object_get_name", grip_json_object_get_name_amxx},
    {"grip_json_object_get_value_at", grip_json_object_get_value_at_amxx},
    {"grip_json_object_has_value", grip_json_object_has_value_amxx},
    {"grip_json_object_set_value", grip_json_object_set_value_amxx},
    {"grip_json_object_set_string", grip_json_object_set_string_amxx},
    {"grip_json_object_set_number", grip_json_object_set_number_amxx},
    {"grip_json_object_set_float", grip_json_object_set_float_amxx},
    {"grip_json_object_set_bool", grip_json_object_set_bool_amxx},
    {"grip_json_object_set_null", grip_json_object_set_null_amxx},
    {"grip_json_object_remove", grip_json_object_remove_amxx},
    {"grip_json_object_clear", grip_json_object_clear_amxx},
    {"grip_json_serial_size", grip_json_serial_size_amxx},
    {"grip_json_serial_to_string", grip_json_serial_to_string_amxx},
    {"grip_json_serial_to_file", grip_json_serial_to_file_amxx},
    {"grip_json_validate", grip_json_validate_amxx},
    {"grip_body_from_json", grip_body_from_json_amxx},
	{nullptr, nullptr}
};

static void PrintVersion()
{
	MF_PrintSrvConsole("gRIP Version: %s\n", MODULE_VERSION);
	MF_PrintSrvConsole("Build Date: %s\n", __DATE__ " " __TIME__);
	MF_PrintSrvConsole("Author: %s\n", MODULE_AUTHOR);
	MF_PrintSrvConsole("Support: %s\n", MODULE_URL);

	if (CI_COMMIT_REF_NAME[0] != '\0')
	{
		MF_PrintSrvConsole("Branch: %s\n", CI_COMMIT_REF_NAME);
	}

	if (CI_COMMIT_SHORT_SHA[0] != '\0')
	{
		MF_PrintSrvConsole("Short SHA: %s\n", CI_COMMIT_SHORT_SHA);
	}

	if (CI_PROJECT_URL[0] != '\0' && CI_COMMIT_SHA[0] != '\0')
	{
		MF_PrintSrvConsole("Commit: %s/-/commit/%s\n", CI_PROJECT_URL, CI_COMMIT_SHA);
	}
	else if (CI_COMMIT_SHA[0] != '\0')
	{
		MF_PrintSrvConsole("Commit SHA: %s\n", CI_COMMIT_SHA);
	}

	if (CI_JOB_URL[0] != '\0')
	{
		MF_PrintSrvConsole("CI Job URL: %s\n", CI_JOB_URL);
	}

	if (CI_PIPELINE_URL[0] != '\0')
	{
		MF_PrintSrvConsole("CI Pipeline URL: %s\n", CI_PIPELINE_URL);
	}

	if (CI_RUNNER_DESCRIPTION[0] != '\0')
	{
		MF_PrintSrvConsole("Built on: %s\n", CI_RUNNER_DESCRIPTION);
	}
}

void CommandGrip()
{
	const char *cmd = CMD_ARGV(1);

	if (!cmd || !cmd[0] || !GRIP_STRCASECMP(cmd, "version"))
	{
		PrintVersion();
		return;
	}

	MF_PrintSrvConsole("\n Usage: grip < command >\n");
	MF_PrintSrvConsole(" Commands:\n");
	MF_PrintSrvConsole("   version    - Display build and CI information.\n");
	MF_PrintSrvConsole("\n");
}

void OnMetaAttach()
{
	REG_SVR_COMMAND("grip", CommandGrip);
}

void init_grip() {
	if(!grip_is_initialized()) {
		grip_init(log_error, print_server_console,
		          MF_BuildPathname("%s/grip.ini", MF_GetLocalInfo("amxx_configsdir", "addons/amxmodx/configs")));
	}
}

void OnAmxxAttach()
{
	init_grip();
	MF_AddNatives(grip_exports);
}

void OnPluginsLoaded() {
	init_grip();
}
void OnPluginsUnloaded() {
	// AMX Mod X has already freed the plugins' forwards: drop every request
	// and handle without running any handler.
	grip_deinit();
}

void OnAmxxDetach() {
	// Stop the HTTP threads before the module is unloaded.
	grip_shutdown();
}

void StartFrame() {
	init_grip();
	grip_process_request();
	RETURN_META(MRES_IGNORED);
}
