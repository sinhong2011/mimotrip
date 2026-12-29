#pragma once
#ifdef __cplusplus
extern "C" {
#endif
int MimoGoStart(int kind, void *data, int length, int descriptor);
void MimoGoStop(void);
#ifdef __cplusplus
}
#endif
