//_DEFINES

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision mediump float;

#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;
uniform vec4 u_in[32];
uniform vec4 u_out[32];
uniform int key_count;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

void main() {
    vec4 colour = texture2D(tex, v_coords);

#if defined(NO_ALPHA)
    colour.a = 1.0;
#endif

    for (int i = 0; i < key_count; i++) {
        vec3 diff = abs(colour.rgb - u_in[i].rgb);

        // u_in[i].a is passed as the tolerance float
        if (all(lessThan(diff, vec3(u_in[i].a)))) {
            // premultiply the rgb with alpha
            colour = vec4(u_out[i].rgb * u_out[i].a, u_out[i].a);
            break;
        }
    }
    
    gl_FragColor = colour * alpha;
}
