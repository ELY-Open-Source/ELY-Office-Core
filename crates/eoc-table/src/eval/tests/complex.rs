use super::*;

#[test]
fn excel_calculates_hyperbolic_functions_further_than_circular_ones() {
    let (model, at) = book();
    let refused = [
        ("IMSIN", "239.7-710i"),
        ("IMSIN", "239.7+710i"),
        ("IMSIN", "239.7-709.9i"),
        ("IMCOS", "239.7-710i"),
        ("IMCOS", "239.7+710i"),
        ("IMCOS", "1-745i"),
        ("IMSINH", "712+1i"),
        ("IMSINH", "709.95+3.379i"),
        ("IMCOSH", "-710.2-0.275i"),
        ("IMCOSH", "745+1i"),
    ];
    for (name, number) in refused {
        let result = run(&model, at, &format!("={name}(\"{number}\")")).unwrap();
        assert_eq!(result.values, [Error("#NUM!".into())], "{name} {number}");
    }
    for (name, number, expected) in [
        (
            "IMSINH",
            "-710+239.7i",
            "-6.5973095379183E+307+9.01353550177951E+307i",
        ),
        (
            "IMSINH",
            "710+239.7i",
            "6.5973095379183E+307+9.01353550177951E+307i",
        ),
        (
            "IMSINH",
            "-709.9+1i",
            "-5.46084096004027E+307+8.50475589427818E+307i",
        ),
        (
            "IMCOSH",
            "-710+239.7i",
            "6.5973095379183E+307-9.01353550177951E+307i",
        ),
        (
            "IMCOSH",
            "710+239.7i",
            "6.5973095379183E+307+9.01353550177951E+307i",
        ),
        (
            "IMCOSH",
            "-709.9+1i",
            "5.46084096004027E+307-8.50475589427818E+307i",
        ),
    ] {
        let result = run(&model, at, &format!("={name}(\"{number}\")")).unwrap();
        assert_eq!(result.values, [Text(expected.into())], "{name} {number}");
    }
}
