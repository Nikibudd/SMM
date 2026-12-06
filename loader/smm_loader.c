/* SMM's DLL mod loader.
 *
 * In a profile with DLL mods, SMM puts this into the profile's game copy as
 * Release\vcruntime140_1.dll, with the game's own copy next to it as
 * vcruntime140_1_orig.dll: every export forwards there (smm_loader.def), so
 * the game runs exactly as before. Windows loads it when the game starts;
 * it then loads every DLL in Release\DLLModules (the folder SM-DLL-Injector
 * and the SM Mod Loader use), in name order, from a thread of its own (not
 * inside DllMain), and writes what happened to Logs\smm-dll.log.
 *
 * Only the Windows API (built without the C runtime where the compiler
 * allows): it must not need the C++ runtime it stands in for. */
#include <windows.h>

/* The forwards (smm_loader.def says the same for GNU ld; Microsoft's linker
 * wants them as /EXPORT options instead). */
#ifdef _MSC_VER
#pragma comment(linker, "/EXPORT:__CxxFrameHandler4=vcruntime140_1_orig.__CxxFrameHandler4")
#pragma comment(linker, "/EXPORT:__NLG_Dispatch2=vcruntime140_1_orig.__NLG_Dispatch2")
#pragma comment(linker, "/EXPORT:__NLG_Return2=vcruntime140_1_orig.__NLG_Return2")
#endif

#define MAX_MODS 64

static wchar_t release_dir[MAX_PATH];

static void log_line(const wchar_t *text)
{
    wchar_t path[MAX_PATH];
    char utf8[1024];
    SYSTEMTIME t;
    wchar_t line[700];
    HANDLE f;
    int n;
    DWORD written;

    lstrcpynW(path, release_dir, MAX_PATH - 32);
    lstrcatW(path, L"..\\Logs\\smm-dll.log");
    f = CreateFileW(path, FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (f == INVALID_HANDLE_VALUE)
        return;
    GetLocalTime(&t);
    line[0] = L'[';
    line[1] = (wchar_t)(L'0' + t.wHour / 10);
    line[2] = (wchar_t)(L'0' + t.wHour % 10);
    line[3] = L':';
    line[4] = (wchar_t)(L'0' + t.wMinute / 10);
    line[5] = (wchar_t)(L'0' + t.wMinute % 10);
    line[6] = L':';
    line[7] = (wchar_t)(L'0' + t.wSecond / 10);
    line[8] = (wchar_t)(L'0' + t.wSecond % 10);
    line[9] = L']';
    line[10] = L' ';
    line[11] = 0;
    lstrcpynW(line + 11, text, 680);
    lstrcatW(line, L"\r\n");
    n = WideCharToMultiByte(CP_UTF8, 0, line, -1, utf8, sizeof(utf8), NULL, NULL);
    if (n > 1)
        WriteFile(f, utf8, (DWORD)(n - 1), &written, NULL);
    CloseHandle(f);
}

static void log_two(const wchar_t *a, const wchar_t *b)
{
    wchar_t line[600];
    lstrcpynW(line, a, 300);
    lstrcatW(line, b);
    log_line(line);
}

static DWORD WINAPI load_mods(LPVOID unused)
{
    static wchar_t names[MAX_MODS][MAX_PATH];
    wchar_t pattern[MAX_PATH], path[MAX_PATH], number[16];
    WIN32_FIND_DATAW found;
    HANDLE find;
    int count = 0, loaded = 0, i, j;
    (void)unused;

    lstrcpynW(pattern, release_dir, MAX_PATH - 32);
    lstrcatW(pattern, L"DLLModules\\*.dll");
    find = FindFirstFileW(pattern, &found);
    if (find == INVALID_HANDLE_VALUE) {
        log_line(L"SMM loader: no DLLModules folder or no DLLs in it");
        return 0;
    }
    do {
        if (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)
            continue;
        if (count == MAX_MODS) {
            log_line(L"SMM loader: more than 64 DLL mods, the rest are skipped");
            break;
        }
        lstrcpynW(names[count++], found.cFileName, MAX_PATH);
    } while (FindNextFileW(find, &found));
    FindClose(find);

    /* Name order, ignoring case: the load order SMM documents. */
    for (i = 1; i < count; i++) {
        for (j = i; j > 0 && lstrcmpiW(names[j - 1], names[j]) > 0; j--) {
            wchar_t tmp[MAX_PATH];
            lstrcpyW(tmp, names[j]);
            lstrcpyW(names[j], names[j - 1]);
            lstrcpyW(names[j - 1], tmp);
        }
    }

    for (i = 0; i < count; i++) {
        lstrcpynW(path, release_dir, MAX_PATH);
        lstrcatW(path, L"DLLModules\\");
        if (lstrlenW(path) + lstrlenW(names[i]) >= MAX_PATH)
            continue;
        lstrcatW(path, names[i]);
        if (LoadLibraryExW(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH)) {
            log_two(L"loaded ", names[i]);
            loaded++;
        } else {
            DWORD e = GetLastError();
            int k = 15;
            number[k] = 0;
            do {
                number[--k] = (wchar_t)(L'0' + e % 10);
                e /= 10;
            } while (e && k > 0);
            log_two(L"couldn't load ", names[i]);
            log_two(L"  Windows error ", number + k);
        }
    }
    return 0;
}

BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved)
{
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        wchar_t *slash;
        HANDLE thread;
        DisableThreadLibraryCalls(instance);
        if (!GetModuleFileNameW(instance, release_dir, MAX_PATH))
            return TRUE;
        slash = release_dir + lstrlenW(release_dir);
        while (slash > release_dir && slash[-1] != L'\\')
            slash--;
        *slash = 0;
        log_line(L"SMM loader: the game started, loading DLL mods");
        /* The thread starts once the process has finished loading, outside
         * the loader lock that DllMain runs under. */
        thread = CreateThread(NULL, 0, load_mods, NULL, 0, NULL);
        if (thread)
            CloseHandle(thread);
    }
    return TRUE;
}
