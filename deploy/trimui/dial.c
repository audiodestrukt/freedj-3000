/* dial: a root shell for development that calls out to the computers in a
 * list, again every 3 s, because stock TrimUI firmware runs no SSH server.
 *
 *   dial <hosts-file> <port>
 *   dial get <host> <port> <file>     one stream from host:port into file
 *                                     (r36sh.py --put, with R36SH_GET set)
 *
 * On the computer: R36SH_HOST=<its address> R36SH_PORT=<port> deploy/r36/r36sh.py
 * Built static (no libraries needed) by deploy/trimui/package.sh.  Only for
 * a trusted network: whoever listens on that port gets a shell. */
#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

static void session(const char *host, int port) {
    struct sockaddr_in a = {0};
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    if (inet_pton(AF_INET, host, &a.sin_addr) != 1) return;
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) != 0) { close(fd); return; }
    pid_t pid = fork();
    if (pid == 0) {
        dup2(fd, 0); dup2(fd, 1); dup2(fd, 2);
        if (fd > 2) close(fd);
        execl("/bin/sh", "sh", (char *)0);
        _exit(127);
    }
    close(fd);
    if (pid > 0) waitpid(pid, 0, 0);
}

static int get(const char *host, int port, const char *path) {
    struct sockaddr_in a = {0};
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    if (inet_pton(AF_INET, host, &a.sin_addr) != 1) return 2;
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0 || connect(fd, (struct sockaddr *)&a, sizeof a) != 0) return 1;
    FILE *out = fopen(path, "wb");
    if (!out) return 1;
    char buf[65536];
    ssize_t n;
    while ((n = read(fd, buf, sizeof buf)) > 0) fwrite(buf, 1, (size_t)n, out);
    close(fd);
    return fclose(out) == 0 && n == 0 ? 0 : 1;
}

int main(int argc, char **argv) {
    if (argc == 5 && strcmp(argv[1], "get") == 0) return get(argv[2], atoi(argv[3]), argv[4]);
    if (argc < 3) { fprintf(stderr, "usage: dial <hosts-file> <port>\n"); return 2; }
    int port = atoi(argv[2]);
    for (;;) {
        FILE *f = fopen(argv[1], "r");
        if (f) {
            char line[128];
            while (fgets(line, sizeof line, f)) {
                line[strcspn(line, " \t\r\n#")] = 0;
                if (line[0]) session(line, port);
            }
            fclose(f);
        }
        sleep(3);
    }
}
