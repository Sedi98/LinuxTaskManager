# Saves a photo of an X11 window: shot(window id, file).
import ctypes as C,subprocess,sys
X=C.CDLL('libX11.so.6')
X.XOpenDisplay.restype=C.c_void_p
class Img(C.Structure): _fields_=[('w',C.c_int),('h',C.c_int),('xo',C.c_int),('fmt',C.c_int),('data',C.POINTER(C.c_char)),('bo',C.c_int),('bu',C.c_int),('bbo',C.c_int),('pad',C.c_int),('depth',C.c_int),('bpl',C.c_int),('bpp',C.c_int)]
X.XGetImage.restype=C.POINTER(Img)
X.XGetImage.argtypes=[C.c_void_p,C.c_ulong,C.c_int,C.c_int,C.c_uint,C.c_uint,C.c_ulong,C.c_int]
X.XGetGeometry.argtypes=[C.c_void_p,C.c_ulong]+[C.c_void_p]*7
XC=C.CDLL('libXcomposite.so.1')
XC.XCompositeNameWindowPixmap.restype=C.c_ulong
XC.XCompositeNameWindowPixmap.argtypes=[C.c_void_p,C.c_ulong]
def shot(wid,path):
    d=X.XOpenDisplay(None); w=int(wid,16)
    r=C.c_ulong();x=C.c_int();y=C.c_int();W=C.c_uint();H=C.c_uint();b=C.c_uint();de=C.c_uint()
    w=XC.XCompositeNameWindowPixmap(d,w)
    X.XGetGeometry(d,w,*[C.byref(v) for v in (r,x,y,W,H,b,de)])
    i=X.XGetImage(d,w,0,0,W.value,H.value,0xffffffff,2)
    if not i: raise SystemExit('XGetImage failed')
    i=i.contents; raw=C.string_at(i.data,i.bpl*i.h)
    subprocess.run(['magick','-size',f'{i.w}x{i.h}','-depth','8','bgra:-','-alpha','off',path],input=raw,check=True)
    X.XCloseDisplay.argtypes=[C.c_void_p]; X.XCloseDisplay(d)
if __name__=='__main__': shot(*sys.argv[1:])
