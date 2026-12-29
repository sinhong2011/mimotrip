#pragma once
#include <stddef.h>
#include <stdint.h>
char *mimo_command_v1(const uint8_t *input, size_t len);
void mimo_release_v1(char *ptr);
