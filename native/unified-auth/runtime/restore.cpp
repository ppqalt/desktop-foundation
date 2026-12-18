// Independent of Qt so a renderer crash cannot leave the recovery VT in K_OFF.
#include <fcntl.h>
#include <linux/kd.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <unistd.h>
int main() {
    int fd = open("/dev/tty1", O_RDWR | O_NOCTTY | O_CLOEXEC);
    int mode;
    if (fd < 0 || ioctl(fd, KDGKBMODE, &mode)) return 1;
    if (mode == K_OFF) {
        tcflush(fd, TCIFLUSH);
        if (ioctl(fd, KDSKBMODE, K_UNICODE)) return 1;
    }
    return ioctl(fd, KDSETMODE, KD_TEXT) != 0;
}
